'use strict';

// Window controls for the phone windows of the desktop app. app.js loads this file when the page runs there
// (?desktop=1); in a browser it never loads.
(() => {
  const tauri = window.__TAURI__;
  if (!tauri || !tauri.window) return;

  const win = tauri.window.getCurrentWindow();
  const LogicalSize = (tauri.dpi && tauri.dpi.LogicalSize) || tauri.window.LogicalSize;
  const LogicalPosition = (tauri.dpi && tauri.dpi.LogicalPosition) || tauri.window.LogicalPosition;
  const app = document.getElementById('app');
  const video = document.getElementById('screen');
  const deviceName = document.getElementById('device-name');

  const style = document.createElement('link');
  style.rel = 'stylesheet';
  style.href = 'desktop.css';
  document.head.append(style);
  app.classList.add('desktop');

  // ------------------------------------------------------------ title bar

  const bar = document.createElement('header');
  bar.className = 'titlebar';
  bar.innerHTML = `
    <div class="titlebar-drag" data-tauri-drag-region>
      <img src="icon.svg" alt="" width="16" height="16" data-tauri-drag-region>
      <span class="titlebar-name" data-tauri-drag-region></span>
    </div>
    <div class="titlebar-buttons">
      <button type="button" class="tb-btn" id="tb-pin" title="Keep on top (T)" aria-label="Keep on top" aria-pressed="false">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 2.5h4l-.6 3.8 2.1 2.2H4.5l2.1-2.2z"/><path d="M8 8.5v5"/></svg>
      </button>
      <button type="button" class="tb-btn" id="tb-min" title="Minimize" aria-label="Minimize">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8h9"/></svg>
      </button>
      <button type="button" class="tb-btn" id="tb-max" title="Maximize" aria-label="Maximize">
        <svg viewBox="0 0 16 16" aria-hidden="true" class="when-normal"><rect x="3.5" y="3.5" width="9" height="9" rx="1.5"/></svg>
        <svg viewBox="0 0 16 16" aria-hidden="true" class="when-maximized"><rect x="3.5" y="5.5" width="7" height="7" rx="1.3"/><path d="M5.5 3.5h5.5a1.5 1.5 0 0 1 1.5 1.5v5.5"/></svg>
      </button>
      <button type="button" class="tb-btn close" id="tb-close" title="Close" aria-label="Close">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 4l8 8M12 4l-8 8"/></svg>
      </button>
    </div>`;
  app.prepend(bar);

  const nameLabel = bar.querySelector('.titlebar-name');
  const pinButton = bar.querySelector('#tb-pin');
  const maxButton = bar.querySelector('#tb-max');

  // The viewer renames the phone once it says hello; mirror that in the title bar.
  const syncName = () => { nameLabel.textContent = deviceName.textContent; };
  syncName();
  new MutationObserver(syncName).observe(deviceName, { childList: true, characterData: true, subtree: true });

  const ignore = () => {};
  bar.querySelector('#tb-min').addEventListener('click', () => win.minimize().catch(ignore));
  maxButton.addEventListener('click', () => win.toggleMaximize().catch(ignore));
  bar.querySelector('#tb-close').addEventListener('click', () => win.close().catch(ignore));

  let onTop = false;
  function setOnTop(value) {
    onTop = value;
    pinButton.setAttribute('aria-pressed', String(onTop));
    pinButton.title = onTop ? 'Stop keeping on top (T)' : 'Keep on top (T)';
    win.setAlwaysOnTop(onTop).catch(ignore);
  }
  pinButton.addEventListener('click', () => setOnTop(!onTop));

  async function syncMaximized() {
    try {
      const maximized = await win.isMaximized();
      app.classList.toggle('maximized', maximized);
      maxButton.title = maximized ? 'Restore' : 'Maximize';
      maxButton.setAttribute('aria-label', maxButton.title);
    } catch { /* window closing */ }
  }
  win.onResized(syncMaximized).catch(ignore);
  syncMaximized();

  document.addEventListener('keydown', (event) => {
    if (event.ctrlKey || event.metaKey || event.altKey || event.repeat) return;
    if (event.key.toLowerCase() === 't' && event.target === document.body) {
      event.preventDefault();
      setOnTop(!onTop);
    }
  });

  // The viewer's full screen fills the page; the window follows so it covers the whole display.
  document.addEventListener('fullscreenchange', () => {
    win.setFullscreen(Boolean(document.fullscreenElement)).catch(ignore);
  });

  // ------------------------------------------------------------ phone-shaped window

  // The window takes the phone's shape on the first frame and again when the phone turns, with room for the
  // title bar and the strip of controls, keeping its centre where it was. Other size changes (quality adapting)
  // leave a window the user resized alone.
  let shape = 0;
  video.addEventListener('resize', async () => {
    const { videoWidth: width, videoHeight: height } = video;
    if (!width || !height) return;
    const aspect = width / height;
    if (shape && Math.abs(aspect - shape) / shape < 0.04) return;
    shape = aspect;
    try {
      if (await win.isMaximized() || await win.isFullscreen()) return;
      await fitTo(aspect);
    } catch (error) {
      console.debug('Lumen: window size unchanged', error);
    }
  });

  /** The part of the current display that windows may use, in logical pixels. */
  async function workArea(scale) {
    const monitor = await tauri.window.currentMonitor();
    const area = monitor && (monitor.workArea || { position: monitor.position, size: monitor.size });
    const areaScale = monitor ? monitor.scaleFactor : scale;
    return area
      ? { x: area.position.x / areaScale, y: area.position.y / areaScale, w: area.size.width / areaScale, h: area.size.height / areaScale }
      : { x: 0, y: 0, w: 1920, h: 1080 };
  }

  /** Moves the window so it has this size and its centre stays put, kept inside the display. */
  async function place(w, h, centre, room) {
    const x = Math.round(Math.min(Math.max(centre.x - w / 2, room.x), room.x + room.w - w));
    const y = Math.round(Math.min(Math.max(centre.y - h / 2, room.y), room.y + room.h - h));
    await win.setSize(new LogicalSize(w, h));
    await win.setPosition(new LogicalPosition(x, y));
  }

  async function fitTo(aspect) {
    const scale = await win.scaleFactor();
    const inner = await win.innerSize();
    const outer = await win.outerPosition();
    const room = await workArea(scale);

    const current = { w: inner.width / scale, h: inner.height / scale };
    // The controls go on the right of an upright picture and below a wide one.
    const style = getComputedStyle(app);
    const title = parseFloat(style.getPropertyValue('--title'));
    const strip = parseFloat(style.getPropertyValue('--strip'));
    const extra = aspect >= 1 ? { w: 0, h: title + strip } : { w: strip, h: title };
    // Keep the picture's longer side, then fit the window inside 92 % of the screen.
    const long = Math.max(current.w, current.h - title);
    let w = aspect >= 1 ? long : long * aspect;
    let h = aspect >= 1 ? long / aspect : long;
    const shrink = Math.min(1, (room.w * 0.92 - extra.w) / w, (room.h * 0.92 - extra.h) / h);
    w = Math.round(w * shrink + extra.w);
    h = Math.round(h * shrink + extra.h);

    const centre = { x: outer.x / scale + current.w / 2, y: outer.y / scale + current.h / 2 };
    await place(w, h, centre, room);
  }

  // ------------------------------------------------------------ room for the share picker

  // "Choose what to share" opens inside the page and is wider than a phone-shaped window, which cuts off its
  // buttons. The window grows while it is open and goes back to its size and place afterwards.
  const PICKER = { w: 720, h: 580 };
  const media = navigator.mediaDevices;
  if (media && typeof media.getDisplayMedia === 'function') {
    const pick = media.getDisplayMedia.bind(media);
    media.getDisplayMedia = async (options) => {
      const restore = await makeRoomForPicker().catch(() => null);
      try {
        return await pick(options);
      } finally {
        if (restore) await restore().catch(ignore);
      }
    };
  }

  async function makeRoomForPicker() {
    if (await win.isMaximized() || await win.isFullscreen()) return null;
    const scale = await win.scaleFactor();
    const inner = await win.innerSize();
    const outer = await win.outerPosition();
    const before = { x: outer.x / scale, y: outer.y / scale, w: inner.width / scale, h: inner.height / scale };
    if (before.w >= PICKER.w && before.h >= PICKER.h) return null;

    const room = await workArea(scale);
    const w = Math.round(Math.min(Math.max(before.w, PICKER.w), room.w));
    const h = Math.round(Math.min(Math.max(before.h, PICKER.h), room.h));
    await place(w, h, { x: before.x + before.w / 2, y: before.y + before.h / 2 }, room);
    return async () => {
      await win.setSize(new LogicalSize(Math.round(before.w), Math.round(before.h)));
      await win.setPosition(new LogicalPosition(Math.round(before.x), Math.round(before.y)));
    };
  }
})();
