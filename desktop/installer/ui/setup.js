// Lumen Setup: the install and uninstall screens. The files are changed in Rust (src/setup.rs).
const { invoke, Channel } = window.__TAURI__.core;
const current = window.__TAURI__.window.getCurrentWindow();

const $ = (id) => document.getElementById(id);
const shell = $('window');

const ICONS = {
  desktop: '<svg viewBox="0 0 24 24"><rect x="3" y="4" width="18" height="12.5" rx="2.2"/><path d="M8.5 20h7M12 16.5V20"/></svg>',
  phone: '<svg viewBox="0 0 24 24"><rect x="7" y="2.8" width="10" height="18.4" rx="2.4"/><path d="M10.8 18h2.4"/></svg>',
};

const STEPS = {
  install: {
    unpack: 'Unpacking Lumen',
    shortcuts: 'Adding shortcuts',
    register: 'Adding Lumen to Apps',
    done: 'Done',
  },
  uninstall: {
    shortcuts: 'Removing shortcuts',
    register: 'Removing Lumen from Apps',
    files: 'Deleting files',
    data: 'Deleting saved phones',
    done: 'Done',
  },
};

const KEEP = 'Your saved phones are kept.';
const TICK = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12.5l4.2 4.2L19 7"/></svg>';

let info = null;
let plan = null;
let busy = false;
let optionSet = false;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Sets a line of text and replays its entrance when it changes. */
function text(id, value) {
  const element = $(id);
  if (element.textContent === value) return;
  element.textContent = value;
  element.classList.remove('swap');
  void element.offsetWidth;
  element.classList.add('swap');
}

function where(label, path) {
  const element = $('where');
  element.replaceChildren();
  element.title = path || '';
  if (!path) return;
  const strong = document.createElement('strong');
  strong.textContent = path;
  element.append(`${label} `, strong);
}

function button(id, label, action, { danger = false, disabled = false } = {}) {
  const element = $(id);
  element.hidden = !label;
  element.textContent = label || '';
  element.onclick = action || null;
  element.disabled = disabled;
  element.classList.toggle('danger', danger);
}

function option(kind, checked) {
  const box = $('option');
  box.hidden = !kind;
  if (!kind) return;
  const copy = kind === 'desktop'
    ? { icon: ICONS.desktop, title: 'Desktop shortcut', sub: 'Put Lumen on the desktop too.' }
    : { icon: ICONS.phone, title: 'Saved phones', sub: 'Remove them from this PC too.' };
  $('option-icon').innerHTML = copy.icon;
  $('option-title').textContent = copy.title;
  $('option-sub').textContent = copy.sub;
  // Keep what the person chose when the screen is shown again after a problem.
  if (!optionSet) {
    $('option-input').checked = checked;
    optionSet = true;
  }
}

/** Lists what was done. Each line is [plain text, emphasised text, plain text]. */
function summary(lines) {
  const list = $('summary');
  list.replaceChildren();
  list.hidden = !lines;
  for (const [before, strong, after] of lines || []) {
    const item = document.createElement('li');
    item.innerHTML = TICK;
    const words = document.createElement('span');
    const emphasis = document.createElement('strong');
    emphasis.textContent = strong;
    words.append(before, emphasis, after);
    item.append(words);
    list.append(item);
  }
}

function notice(message) {
  $('notice').hidden = !message;
  $('notice').textContent = message || '';
}

function closable(yes) {
  $('tb-close').disabled = !yes;
}

/** Compares two versions such as 1.1.0; negative when a is older. */
function compare(a, b) {
  const left = a.split('.').map((part) => parseInt(part, 10) || 0);
  const right = b.split('.').map((part) => parseInt(part, 10) || 0);
  for (let i = 0; i < Math.max(left.length, right.length); i += 1) {
    const difference = (left[i] || 0) - (right[i] || 0);
    if (difference) return difference;
  }
  return 0;
}

/** What the install screen offers, given what is on the PC already. */
function installPlan() {
  const version = info.version;
  const had = info.installed;
  if (had === null) {
    return {
      title: 'Install Lumen',
      lede: 'See and hear your phone on this PC, and show this PC on your phone.',
      action: 'Install',
      working: 'Installing Lumen',
      busy: 'Installing…',
    };
  }
  if (had === '' || compare(had, version) === 0) {
    return {
      title: 'Reinstall Lumen',
      lede: `${had ? `Lumen ${had}` : 'Lumen'} is already on this PC. ${KEEP}`,
      action: 'Reinstall',
      working: 'Reinstalling Lumen',
      busy: 'Reinstalling…',
    };
  }
  if (compare(had, version) < 0) {
    return {
      title: 'Update Lumen',
      lede: `Lumen ${had} is on this PC. Updating to ${version} keeps your saved phones.`,
      action: 'Update',
      working: 'Updating Lumen',
      busy: 'Updating…',
    };
  }
  return {
    title: `Go back to Lumen ${version}`,
    lede: `This PC has Lumen ${had}, which is newer. ${KEEP}`,
    action: `Install ${version}`,
    working: `Installing Lumen ${version}`,
    busy: 'Installing…',
  };
}

function ready() {
  shell.dataset.stage = 'ready';
  busy = false;
  closable(true);
  $('progress').hidden = true;
  summary(null);
  notice('');

  if (info.mode === 'install') {
    plan = installPlan();
    text('title', plan.title);
    text('lede', plan.lede);
    option('desktop', info.desktopShortcut);
    where('Installs to', info.dir);
    button('secondary', '');
    button('primary', plan.action, run);
    if (info.running) notice('Lumen is open. Close it before you go on.');
    return;
  }

  if (info.installed === null) {
    text('title', 'Lumen isn’t installed');
    text('lede', 'There’s nothing to remove from this PC.');
    option(null);
    where('');
    button('secondary', '');
    button('primary', 'Close', close);
    return;
  }
  plan = { action: 'Uninstall', working: 'Uninstalling Lumen', busy: 'Uninstalling…' };
  text('title', 'Uninstall Lumen');
  text('lede', `This removes Lumen${info.installed ? ` ${info.installed}` : ''} and its shortcuts from this PC.`);
  option('data', false);
  where('Installed in', info.dir);
  button('secondary', 'Cancel', close);
  button('primary', 'Uninstall', run, { danger: true });
  if (info.running) notice('Lumen is open. Close it before you go on.');
}

/**
 * The progress bar, eased towards the latest share the work reported.
 * The step name follows the bar, not the work, which can finish before the bar has moved.
 */
const bar = (() => {
  const element = $('bar');
  let shown = 0;
  let target = 0;
  let frame = 0;
  let waiting = [];
  let marks = [];

  function label() {
    let name = '';
    for (const mark of marks) if (mark.at <= shown + 0.001) name = mark.name;
    if ($('step').textContent !== name) $('step').textContent = name;
  }

  function paint() {
    const gap = target - shown;
    shown = Math.abs(gap) < 0.002 ? target : shown + Math.min(gap * 0.12, 0.022);
    element.style.setProperty('--done', shown.toFixed(4));
    label();
    const percent = Math.round(shown * 100);
    $('percent').textContent = `${percent}%`;
    element.setAttribute('aria-valuenow', String(percent));
    if (shown !== target) {
      frame = requestAnimationFrame(paint);
      return;
    }
    frame = 0;
    if (shown >= 1) waiting.splice(0).forEach((resolve) => resolve());
  }

  return {
    reset() {
      cancelAnimationFrame(frame);
      frame = 0;
      shown = 0;
      target = 0;
      marks = [];
      element.style.setProperty('--done', '0');
      $('percent').textContent = '0%';
      element.setAttribute('aria-valuenow', '0');
    },
    /** Names the step that starts at this share. */
    mark(share, name) {
      if (!name || (marks.length && marks[marks.length - 1].name === name)) return;
      marks.push({ at: share, name });
      label();
    },
    to(share) {
      target = Math.max(target, Math.min(1, share));
      if (!frame) frame = requestAnimationFrame(paint);
    },
    /** Resolves once the bar shows 100%, or after a while if the window is hidden and not drawing. */
    full() {
      if (shown >= 1) return Promise.resolve();
      return Promise.race([new Promise((resolve) => waiting.push(resolve)), sleep(2500)]);
    },
  };
})();

async function run() {
  if (busy) return;
  busy = true;
  closable(false);
  const installing = info.mode === 'install';
  const steps = STEPS[info.mode];
  const choice = $('option-input').checked;

  shell.dataset.stage = 'working';
  notice('');
  $('option').hidden = true;
  $('progress').hidden = false;
  text('title', plan.working);
  text('lede', 'This takes a few seconds.');
  button('secondary', '');
  button('primary', plan.busy, null, { disabled: true, danger: !installing });
  bar.reset();
  bar.mark(0, installing ? steps.unpack : steps.shortcuts);

  const channel = new Channel();
  channel.onmessage = (progress) => {
    bar.mark(progress.done, steps[progress.step]);
    bar.to(progress.done);
  };

  const started = performance.now();
  try {
    if (installing) {
      await invoke('install', { desktopShortcut: choice, onProgress: channel });
    } else {
      await invoke('uninstall', { removeData: choice, onProgress: channel });
    }
    bar.to(1);
    await bar.full();
    // A fast PC finishes in a blink; a short pause lets the bar read as one smooth run.
    await sleep(Math.max(250, 1100 - (performance.now() - started)));
    done(installing, choice);
  } catch (failure) {
    failed(failure);
  }
}

/** `choice` is the switch on the first screen: the desktop shortcut, or deleting the saved phones. */
function done(installing, choice) {
  shell.dataset.stage = 'done';
  busy = false;
  closable(true);
  $('progress').hidden = true;
  where('');
  if (installing && info.update) {
    // Lumen started this setup to update itself: open it again straight away.
    text('title', `Lumen ${info.version} is installed`);
    text('lede', 'Lumen opens again in a moment.');
    summary(null);
    button('secondary', '');
    open();
    return;
  }
  if (installing) {
    text('title', 'Lumen is ready');
    text('lede', 'Next, open Lumen on your phone and tap Go live.');
    summary([
      ['Added to the ', 'Start menu', ''],
      ...(choice ? [['Shortcut on the ', 'desktop', '']] : []),
      ['Listed in ', 'Settings > Apps', ', where you can uninstall it'],
    ]);
    button('secondary', 'Close', close);
    button('primary', 'Open Lumen', open);
  } else {
    text('title', 'Lumen is uninstalled');
    text('lede', choice
      ? 'Nothing of Lumen is left on this PC.'
      : 'Your saved phones stay, in case you install Lumen again.');
    summary([
      ['', 'Shortcuts', ' removed'],
      ['Removed from ', 'Settings > Apps', ''],
      ['Saved phones ', choice ? 'deleted' : 'kept', ''],
    ]);
    button('secondary', '');
    button('primary', 'Close', close);
  }
}

function failed(failure) {
  ready();
  const kind = failure && failure.kind;
  if (kind === 'running') {
    notice('Lumen is still open. Close it, then try again.');
  } else if (kind === 'missing') {
    notice('Lumen isn’t installed any more.');
  } else {
    notice(`Setup couldn’t finish. ${(failure && failure.message) || failure}`);
  }
  $('primary').textContent = 'Try again';
}

async function open() {
  button('primary', 'Opening…', null, { disabled: true });
  try {
    await invoke('open_lumen');
  } catch (failure) {
    notice(`Lumen couldn’t start. ${(failure && failure.message) || failure}`);
    button('primary', 'Open Lumen', open);
  }
}

function close() {
  current.close();
}

$('tb-min').addEventListener('click', () => current.minimize());
$('tb-close').addEventListener('click', () => {
  if (!busy) close();
});

// A setup screen has nothing to reload, print or search.
document.addEventListener('keydown', (event) => {
  const key = event.key.toLowerCase();
  if (event.key === 'F5' || ((event.ctrlKey || event.metaKey) && ['r', 'p', 'f', 'g', 'u'].includes(key))) {
    event.preventDefault();
  }
});
document.addEventListener('contextmenu', (event) => event.preventDefault());

(async () => {
  try {
    info = await invoke('overview');
    const name = info.mode === 'install' ? 'Lumen Setup' : 'Uninstall Lumen';
    shell.dataset.mode = info.mode;
    document.title = name;
    $('brand').textContent = name;
    await document.fonts.ready;
    ready();
    // Started by Lumen to update itself: no questions, the shortcuts stay as they are.
    if (info.update) run();
  } catch (failure) {
    shell.dataset.stage = 'ready';
    text('title', 'Setup couldn’t start');
    text('lede', String((failure && failure.message) || failure));
    button('primary', 'Close', close);
  }
})();
