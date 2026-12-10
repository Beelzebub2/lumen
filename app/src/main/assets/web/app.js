'use strict';

(() => {
  const $ = (id) => document.getElementById(id);

  const app = $('app');
  const video = $('screen');
  const pinBox = $('pin-box');
  const pinInput = $('pin-input');
  const pinCells = Array.from(pinBox.querySelectorAll('.pin-cell'));
  const pinForm = $('pin-form');
  const connectButton = $('connect');
  const gateMessage = $('gate-message');
  const statusSpinner = $('status-spinner');
  const statusTitle = $('status-title');
  const statusDetail = $('status-detail');
  const statusPrimary = $('status-primary');
  const statusSecondary = $('status-secondary');
  const statsPanel = $('stats');
  const toolbar = $('toolbar');
  const statsButton = $('btn-stats');
  const shotButton = $('btn-shot');
  const pipButton = $('btn-pip');
  const fullscreenButton = $('btn-fullscreen');
  const disconnectButton = $('btn-disconnect');
  const deviceName = $('device-name');
  const toastEl = $('toast');

  const PIN_LENGTH = 6;
  const PIN_KEY = `lumen.pin.${location.host}`;
  const STATS_KEY = 'lumen.stats';

  const storage = {
    get(key) { try { return localStorage.getItem(key); } catch { return null; } },
    set(key, value) { try { localStorage.setItem(key, value); } catch { /* private mode */ } },
    remove(key) { try { localStorage.removeItem(key); } catch { /* private mode */ } },
  };

  const state = {
    pin: null,
    ws: null,
    pc: null,
    generation: 0,
    hadWelcome: false,
    stopReason: null,
    halted: false,
    retryDelay: 1000,
    retryTimer: 0,
    connectTimer: 0,
    liveTimer: 0,
    disconnectTimer: 0,
    lockTimer: 0,
    statsTimer: 0,
    lastStats: null,
  };

  const changePinButton = {
    label: 'Use a different PIN',
    action: () => {
      storage.remove(PIN_KEY);
      showGate();
    },
  };

  // ---------------------------------------------------------------- views

  function setView(view) {
    app.dataset.view = view;
    if (view !== 'gate') setChecking(false);
    if (view !== 'live') {
      app.classList.remove('idle');
      stopStats();
    }
  }

  function configureButton(button, config) {
    if (!config) {
      button.hidden = true;
      button.onclick = null;
      return;
    }
    button.hidden = false;
    button.textContent = config.label;
    button.onclick = config.action;
  }

  function showStatus({ title, detail = '', spinner = true, primary = null, secondary = null }) {
    statusTitle.textContent = title;
    statusDetail.textContent = detail;
    statusSpinner.hidden = !spinner;
    configureButton(statusPrimary, primary);
    configureButton(statusSecondary, secondary);
    setView('status');
  }

  function showGate(message = '', isError = false) {
    state.halted = true;
    clearTimeout(state.retryTimer);
    teardown();
    exitFullscreen();
    setChecking(false);
    pinInput.value = '';
    setGateMessage(message, isError);
    renderPin();
    setView('gate');
    if (isError) {
      pinBox.classList.remove('shake');
      void pinBox.offsetWidth; // restart the animation
      pinBox.classList.add('shake');
    }
    focusPin();
  }

  // While the phone checks a typed PIN the gate stays up and its cells light up in turn.
  function setChecking(checking) {
    pinBox.classList.toggle('sending', checking);
    pinInput.readOnly = checking;
    renderPin();
  }

  function setGateMessage(message, isError) {
    gateMessage.textContent = message;
    gateMessage.classList.toggle('error', Boolean(isError));
  }

  function toast(message) {
    toastEl.textContent = message;
    toastEl.classList.add('show');
    clearTimeout(toast.timer);
    toast.timer = setTimeout(() => toastEl.classList.remove('show'), 1800);
  }

  // ---------------------------------------------------------------- PIN entry

  function focusPin() {
    requestAnimationFrame(() => pinInput.focus({ preventScroll: true }));
  }

  function renderPin() {
    const value = pinInput.value;
    const focused = document.activeElement === pinInput;
    pinCells.forEach((cell, index) => {
      cell.textContent = value[index] || '';
      cell.classList.toggle('filled', index < value.length);
      cell.classList.toggle('active', focused && index === Math.min(value.length, PIN_LENGTH - 1));
    });
    connectButton.disabled = value.length !== PIN_LENGTH || state.lockTimer !== 0 || pinBox.classList.contains('sending');
  }

  function lockGate(seconds) {
    clearInterval(state.lockTimer);
    let remaining = Math.max(1, Math.round(seconds));
    const tick = () => {
      if (remaining <= 0) {
        clearInterval(state.lockTimer);
        state.lockTimer = 0;
        setGateMessage('You can try again now.', false);
        renderPin();
        return;
      }
      setGateMessage(`Too many wrong PINs. Try again in ${remaining} s.`, true);
      remaining -= 1;
    };
    state.lockTimer = setInterval(tick, 1000);
    tick();
    renderPin();
  }

  pinInput.addEventListener('input', () => {
    const digits = pinInput.value.replace(/\D/g, '').slice(0, PIN_LENGTH);
    if (digits !== pinInput.value) pinInput.value = digits;
    if (!state.lockTimer) setGateMessage('', false);
    renderPin();
    if (digits.length === PIN_LENGTH && !connectButton.disabled) submitPin();
  });
  pinInput.addEventListener('focus', renderPin);
  pinInput.addEventListener('blur', renderPin);
  pinBox.addEventListener('click', focusPin);
  pinForm.addEventListener('submit', (event) => {
    event.preventDefault();
    submitPin();
  });

  function submitPin() {
    const pin = pinInput.value;
    if (!/^\d{6}$/.test(pin) || state.lockTimer) return;
    pinInput.blur();
    start(pin, true);
  }

  // ---------------------------------------------------------------- connection

  // From the gate, the PIN card stays up until the phone answers; otherwise a status card shows progress.
  function start(pin, fromGate = false) {
    state.pin = pin;
    state.halted = false;
    state.retryDelay = 1000;
    if (fromGate && app.dataset.view === 'gate') {
      setGateMessage('Checking the PIN…', false);
      setChecking(true);
    } else {
      showStatus({ title: 'Connecting…', detail: 'Reaching your phone on the local network.' });
    }
    connect();
  }

  function connect() {
    clearTimeout(state.retryTimer);
    teardown();
    const generation = ++state.generation;
    state.hadWelcome = false;
    state.stopReason = null;

    let ws;
    try {
      ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/signal`);
    } catch (error) {
      console.warn('Lumen: could not open the signaling socket', error);
      onConnectionLost();
      return;
    }
    state.ws = ws;
    // A phone that is off the network can take a long time to refuse; give up early and retry.
    state.connectTimer = setTimeout(() => {
      if (generation === state.generation && !state.hadWelcome) ws.close();
    }, 8000);

    let chain = Promise.resolve();
    ws.addEventListener('open', () => {
      if (generation === state.generation) send({ type: 'hello', pin: state.pin });
    });
    ws.addEventListener('message', (event) => {
      if (generation !== state.generation || typeof event.data !== 'string') return;
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      // Recorded at once: the socket can close before queued messages are handled.
      if (message.type === 'bye') {
        state.stopReason = message.reason || 'bye';
        return;
      }
      chain = chain
        .then(() => handleMessage(message, generation))
        .catch((error) => {
          console.warn('Lumen:', error);
          if (generation === state.generation) reconnectSoon();
        });
    });
    ws.addEventListener('close', () => {
      if (generation !== state.generation) return;
      state.ws = null;
      onConnectionLost();
    });
  }

  function send(message) {
    const ws = state.ws;
    if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(message));
  }

  async function handleMessage(message, generation) {
    switch (message.type) {
      case 'welcome': {
        state.hadWelcome = true;
        state.retryDelay = 1000;
        clearTimeout(state.connectTimer);
        storage.set(PIN_KEY, state.pin);
        const name = typeof message.device === 'string' && message.device ? message.device : 'Phone';
        deviceName.textContent = name;
        document.title = `${name} · Lumen`;
        if (app.dataset.view !== 'live') {
          showStatus({ title: 'Starting the stream…', detail: `Connected to ${name}.` });
        }
        clearTimeout(state.liveTimer);
        state.liveTimer = setTimeout(() => {
          if (generation === state.generation && app.dataset.view !== 'live') reconnectSoon();
        }, 20000);
        break;
      }
      case 'offer':
        await acceptOffer(message.sdp, generation);
        break;
      case 'ice':
        if (state.pc && message.candidate) {
          try {
            await state.pc.addIceCandidate({
              candidate: message.candidate,
              sdpMid: message.sdpMid ?? null,
              sdpMLineIndex: message.sdpMLineIndex ?? null,
            });
          } catch (error) {
            console.debug('Lumen: ICE candidate ignored', error);
          }
        }
        break;
      case 'error':
        handleServerError(message);
        break;
      default:
        break;
    }
  }

  function handleServerError(message) {
    switch (message.code) {
      case 'bad_pin':
        storage.remove(PIN_KEY);
        showGate('That PIN is not right. Check the PIN in the Lumen app on your phone.', true);
        break;
      case 'locked':
        storage.remove(PIN_KEY);
        showGate('', true);
        lockGate(Number(message.retryAfter) || 60);
        break;
      case 'busy':
        state.halted = true;
        teardown();
        showStatus({
          title: 'Too many viewers',
          detail: 'Up to 4 browsers can watch at the same time. Close another viewer and try again.',
          spinner: false,
          primary: { label: 'Try again', action: () => start(state.pin) },
          secondary: changePinButton,
        });
        break;
      default:
        // Temporary problem; the socket closes next and the page reconnects.
        break;
    }
  }

  async function acceptOffer(sdp, generation) {
    const pc = createPeer(generation);
    await pc.setRemoteDescription({ type: 'offer', sdp });
    if (generation !== state.generation) return;
    const answer = await pc.createAnswer();
    await pc.setLocalDescription(answer);
    if (generation !== state.generation) return;
    send({ type: 'answer', sdp: pc.localDescription.sdp });
  }

  function createPeer(generation) {
    closePeer();
    const pc = new RTCPeerConnection({ iceServers: [], bundlePolicy: 'max-bundle' });
    state.pc = pc;

    pc.addEventListener('icecandidate', (event) => {
      if (generation !== state.generation || !event.candidate || !event.candidate.candidate) return;
      send({
        type: 'ice',
        candidate: event.candidate.candidate,
        sdpMid: event.candidate.sdpMid,
        sdpMLineIndex: event.candidate.sdpMLineIndex,
      });
    });

    pc.addEventListener('track', (event) => {
      if (generation !== state.generation) return;
      tuneReceiver(event.receiver);
      const stream = (event.streams && event.streams[0]) || new MediaStream([event.track]);
      if (video.srcObject !== stream) video.srcObject = stream;
      playVideo();
    });

    pc.addEventListener('connectionstatechange', () => {
      if (generation !== state.generation) return;
      switch (pc.connectionState) {
        case 'connected':
          clearTimeout(state.disconnectTimer);
          if (video.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA) goLive();
          break;
        case 'disconnected':
          // Wi-Fi hiccups often recover by themselves.
          clearTimeout(state.disconnectTimer);
          state.disconnectTimer = setTimeout(() => {
            if (generation === state.generation && pc.connectionState === 'disconnected') reconnectSoon();
          }, 4000);
          break;
        case 'failed':
          reconnectSoon();
          break;
        default:
          break;
      }
    });
    return pc;
  }

  // Ask the browser for the smallest playout delay it supports.
  function tuneReceiver(receiver) {
    try {
      if ('jitterBufferTarget' in receiver) receiver.jitterBufferTarget = 0;
    } catch { /* unsupported */ }
    try {
      if ('playoutDelayHint' in receiver) receiver.playoutDelayHint = 0;
    } catch { /* unsupported */ }
  }

  function playVideo() {
    const promise = video.play();
    if (promise && typeof promise.catch === 'function') promise.catch(() => { /* retried on next frame */ });
  }

  function goLive() {
    if (!state.pc || state.halted) return;
    clearTimeout(state.liveTimer);
    if (app.dataset.view !== 'live') {
      setView('live');
      poke();
    }
    trackPaintedFrames();
    if (!statsPanel.hidden) startStats();
  }

  function onConnectionLost() {
    clearTimeout(state.connectTimer);
    clearTimeout(state.liveTimer);
    closePeer();
    if (state.halted) return;
    if (state.stopReason === 'stopped') {
      exitFullscreen();
      showStatus({
        title: 'Sharing stopped',
        detail: 'Start sharing again in the Lumen app and this page reconnects by itself.',
        secondary: changePinButton,
      });
      state.retryDelay = 2000;
    } else if (!state.hadWelcome) {
      showStatus({
        title: 'Waiting for your phone',
        detail: 'Open Lumen on your phone and tap Go live. This page connects automatically.',
        secondary: changePinButton,
      });
    } else {
      showStatus({
        title: 'Reconnecting…',
        detail: 'The connection to your phone was interrupted.',
        secondary: changePinButton,
      });
    }
    scheduleReconnect();
  }

  function reconnectSoon() {
    if (state.halted) return;
    teardown();
    showStatus({
      title: 'Reconnecting…',
      detail: 'The connection to your phone was interrupted.',
      secondary: changePinButton,
    });
    state.retryDelay = 600;
    scheduleReconnect();
  }

  function scheduleReconnect() {
    clearTimeout(state.retryTimer);
    const wait = state.retryDelay;
    state.retryDelay = Math.min(Math.round(state.retryDelay * 1.6), 5000);
    state.retryTimer = setTimeout(() => {
      if (!state.halted) connect();
    }, wait);
  }

  function closePeer() {
    stopStats();
    const pc = state.pc;
    state.pc = null;
    if (pc) {
      try { pc.close(); } catch { /* already closed */ }
    }
    if (video.srcObject) video.srcObject = null;
  }

  // Drops the current connection without triggering reconnect logic for it.
  function teardown() {
    state.generation += 1;
    clearTimeout(state.connectTimer);
    clearTimeout(state.liveTimer);
    clearTimeout(state.disconnectTimer);
    const ws = state.ws;
    state.ws = null;
    if (ws) {
      try {
        if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: 'bye' }));
        ws.close();
      } catch { /* already closed */ }
    }
    closePeer();
  }

  function disconnect() {
    state.halted = true;
    clearTimeout(state.retryTimer);
    teardown();
    exitFullscreen();
    showStatus({
      title: 'Disconnected',
      detail: 'You stopped watching. Your phone keeps sharing until you stop it there.',
      spinner: false,
      primary: { label: 'Reconnect', action: () => start(state.pin) },
      secondary: changePinButton,
    });
  }

  video.addEventListener('playing', goLive);
  video.addEventListener('loadeddata', goLive);

  // ---------------------------------------------------------------- toolbar

  let idleTimer = 0;
  let toolbarHovered = false;

  function poke() {
    if (app.dataset.view !== 'live') return;
    app.classList.remove('idle');
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      if (!toolbarHovered && app.dataset.view === 'live') app.classList.add('idle');
    }, 2600);
  }

  document.addEventListener('mousemove', poke, { passive: true });
  document.addEventListener('pointerdown', poke, { passive: true });
  toolbar.addEventListener('mouseenter', () => {
    toolbarHovered = true;
    app.classList.remove('idle');
  });
  toolbar.addEventListener('mouseleave', () => {
    toolbarHovered = false;
    poke();
  });

  function isFullscreen() {
    return Boolean(document.fullscreenElement || document.webkitFullscreenElement);
  }

  async function toggleFullscreen() {
    try {
      if (isFullscreen()) {
        await exitFullscreen();
      } else if (app.requestFullscreen) {
        await app.requestFullscreen({ navigationUI: 'hide' });
      } else if (app.webkitRequestFullscreen) {
        app.webkitRequestFullscreen();
      }
    } catch (error) {
      console.debug('Lumen: full screen unavailable', error);
    }
  }

  function exitFullscreen() {
    if (!isFullscreen()) return Promise.resolve();
    if (document.exitFullscreen) return document.exitFullscreen().catch(() => {});
    if (document.webkitExitFullscreen) document.webkitExitFullscreen();
    return Promise.resolve();
  }

  function syncFullscreen() {
    const full = isFullscreen();
    app.classList.toggle('fullscreen', full);
    fullscreenButton.title = full ? 'Exit full screen (F)' : 'Full screen (F)';
    fullscreenButton.setAttribute('aria-label', full ? 'Exit full screen' : 'Full screen');
  }

  document.addEventListener('fullscreenchange', syncFullscreen);
  document.addEventListener('webkitfullscreenchange', syncFullscreen);
  video.addEventListener('dblclick', toggleFullscreen);

  async function togglePictureInPicture() {
    try {
      if (document.pictureInPictureElement) await document.exitPictureInPicture();
      else await video.requestPictureInPicture();
    } catch (error) {
      toast('Picture in picture is not available');
    }
  }

  function saveScreenshot() {
    if (!video.videoWidth || !video.videoHeight) return;
    const canvas = document.createElement('canvas');
    canvas.width = video.videoWidth;
    canvas.height = video.videoHeight;
    canvas.getContext('2d').drawImage(video, 0, 0, canvas.width, canvas.height);
    canvas.toBlob((blob) => {
      if (!blob) return;
      const url = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = url;
      link.download = `lumen-${timestamp()}.png`;
      document.body.appendChild(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 2000);
      toast('Screenshot saved');
    }, 'image/png');
  }

  function timestamp() {
    const d = new Date();
    const pad = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
  }

  // ---------------------------------------------------------------- frame pacing

  // Frames the browser actually painted, counted with requestVideoFrameCallback where available. At 120 fps
  // this shows whether the PC keeps up, separately from what arrived over the network.
  const paint = { presented: null, token: 0 };

  function trackPaintedFrames() {
    if (typeof video.requestVideoFrameCallback !== 'function') return;
    const token = ++paint.token;
    const onFrame = (_now, metadata) => {
      if (token !== paint.token) return;
      paint.presented = metadata.presentedFrames;
      video.requestVideoFrameCallback(onFrame);
    };
    video.requestVideoFrameCallback(onFrame);
  }

  // The refresh rate of the display this window is on, from the median gap between recent animation frames.
  // Sampled only while the stats panel is open, and restarted when the page is hidden, because browsers slow
  // down or pause animation frames for background pages.
  const frames = { times: [], running: false };

  function sampleDisplay() {
    if (frames.running) return;
    frames.running = true;
    frames.times = [];
    const step = (time) => {
      if (!state.statsTimer) {
        frames.running = false;
        return;
      }
      frames.times.push(time);
      if (frames.times.length > 61) frames.times.shift();
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }

  function displayRate() {
    const times = frames.times;
    if (document.visibilityState !== 'visible' || times.length < 31) return null;
    const gaps = times.slice(1).map((value, index) => value - times[index]).sort((a, b) => a - b);
    const hz = 1000 / gaps[gaps.length >> 1];
    // Below 45 Hz the browser is throttling this page (battery saver, a covered window), not showing the display.
    return hz >= 45 ? Math.round(hz) : null;
  }

  document.addEventListener('visibilitychange', () => {
    frames.times = [];
  });

  // ---------------------------------------------------------------- statistics

  function setStatsVisible(visible) {
    statsPanel.hidden = !visible;
    statsButton.setAttribute('aria-pressed', String(visible));
    storage.set(STATS_KEY, visible ? '1' : '0');
    if (visible) startStats();
    else stopStats();
  }

  function startStats() {
    stopStats();
    if (statsPanel.hidden || !state.pc) return;
    state.lastStats = null;
    collectStats();
    state.statsTimer = setInterval(collectStats, 1000);
    sampleDisplay();
  }

  function stopStats() {
    clearInterval(state.statsTimer);
    state.statsTimer = 0;
  }

  function setText(id, text) {
    const element = $(id);
    if (element.textContent !== text) element.textContent = text;
  }

  function profileName(fmtp) {
    const match = /profile-level-id=([0-9a-f]{2})/i.exec(fmtp || '');
    if (!match) return '';
    switch (match[1].toLowerCase()) {
      case '64': return ' High';
      case '4d': return ' Main';
      case '42': return ' Baseline';
      default: return '';
    }
  }

  async function collectStats() {
    const pc = state.pc;
    if (!pc) return;
    let report;
    try {
      report = await pc.getStats();
    } catch {
      return;
    }
    if (pc !== state.pc) return;

    let inbound = null;
    let transport = null;
    report.forEach((stat) => {
      if (stat.type === 'inbound-rtp' && stat.kind === 'video') inbound = stat;
      else if (stat.type === 'transport') transport = stat;
    });
    if (!inbound) return;

    const codec = inbound.codecId ? report.get(inbound.codecId) : null;
    let pair = transport && transport.selectedCandidatePairId ? report.get(transport.selectedCandidatePairId) : null;
    if (!pair) {
      report.forEach((stat) => {
        if (stat.type === 'candidate-pair' && stat.nominated && stat.state === 'succeeded') pair = stat;
      });
    }

    const previous = state.lastStats;
    const current = {
      time: inbound.timestamp,
      bytes: inbound.bytesReceived || 0,
      bufferDelay: inbound.jitterBufferDelay || 0,
      bufferCount: inbound.jitterBufferEmittedCount || 0,
      presented: paint.presented,
    };
    state.lastStats = current;

    setText('st-resolution', inbound.frameWidth ? `${inbound.frameWidth} × ${inbound.frameHeight}` : '–');
    const arriving = typeof inbound.framesPerSecond === 'number' ? inbound.framesPerSecond : null;
    setText('st-fps', arriving !== null ? `${Math.round(arriving)} fps` : '–');
    const displayHz = displayRate();
    setText('st-display', displayHz ? `${displayHz} Hz` : '–');
    let shown = null;
    if (previous && current.time > previous.time && current.presented !== null && previous.presented !== null) {
      shown = Math.max(0, (current.presented - previous.presented) / ((current.time - previous.time) / 1000));
      setText('st-shown', `${Math.round(shown)} fps`);
    }
    // Explain dropped frames only when they are really being dropped, not just when the numbers differ.
    const note = $('st-note');
    const capped = displayHz && arriving !== null && shown !== null && arriving > displayHz + 3 && shown < arriving - 3;
    note.hidden = !capped;
    if (capped) {
      setText('st-note', `This display refreshes at ${displayHz} Hz, so it can show ${displayHz} of the ${Math.round(arriving)} frames arriving each second.`);
    }
    if (previous && current.time > previous.time) {
      const mbps = ((current.bytes - previous.bytes) * 8) / ((current.time - previous.time) / 1000) / 1e6;
      setText('st-bitrate', `${mbps.toFixed(mbps < 10 ? 2 : 1)} Mbps`);
      const emitted = current.bufferCount - previous.bufferCount;
      if (emitted > 0) {
        setText('st-buffer', `${Math.round(((current.bufferDelay - previous.bufferDelay) / emitted) * 1000)} ms`);
      }
    }
    setText('st-codec', codec && codec.mimeType ? codec.mimeType.replace(/^video\//i, '') + profileName(codec.sdpFmtpLine) : '–');
    const decoder = inbound.decoderImplementation || '–';
    setText('st-decoder', inbound.powerEfficientDecoder === true ? `${decoder} · GPU` : decoder);
    setText('st-rtt', pair && typeof pair.currentRoundTripTime === 'number' ? `${Math.round(pair.currentRoundTripTime * 1000)} ms` : '–');
    const lost = Math.max(0, inbound.packetsLost || 0);
    const received = inbound.packetsReceived || 0;
    setText('st-loss', received + lost > 0 ? `${((lost / (received + lost)) * 100).toFixed(2)} %` : '–');
    setText('st-dropped', typeof inbound.framesDropped === 'number' ? String(inbound.framesDropped) : '–');
  }

  // ---------------------------------------------------------------- wiring

  statsButton.addEventListener('click', () => setStatsVisible(statsPanel.hidden));
  shotButton.addEventListener('click', saveScreenshot);
  pipButton.addEventListener('click', togglePictureInPicture);
  fullscreenButton.addEventListener('click', toggleFullscreen);
  disconnectButton.addEventListener('click', disconnect);
  if (!document.pictureInPictureEnabled) pipButton.hidden = true;

  document.addEventListener('keydown', (event) => {
    if (app.dataset.view !== 'live' || event.ctrlKey || event.metaKey || event.altKey) return;
    poke();
    switch (event.key.toLowerCase()) {
      case 'f': event.preventDefault(); toggleFullscreen(); break;
      case 's': event.preventDefault(); setStatsVisible(statsPanel.hidden); break;
      case 'p': if (!pipButton.hidden) { event.preventDefault(); togglePictureInPicture(); } break;
      case 'c': event.preventDefault(); saveScreenshot(); break;
      default: break;
    }
  });

  window.addEventListener('online', () => {
    if (!state.halted && !state.ws) connect();
  });
  window.addEventListener('pagehide', () => {
    state.halted = true;
    teardown();
  });
  window.addEventListener('pageshow', (event) => {
    // Restored from the back/forward cache: the old connection is gone.
    if (event.persisted && state.pin) start(state.pin);
  });

  // ---------------------------------------------------------------- start

  const statsWanted = storage.get(STATS_KEY) === '1';
  statsPanel.hidden = !statsWanted;
  statsButton.setAttribute('aria-pressed', String(statsWanted));

  if (typeof RTCPeerConnection !== 'function') {
    state.halted = true;
    showStatus({
      title: 'Browser not supported',
      detail: 'Open this page in a current version of Chrome, Edge, Firefox or Safari.',
      spinner: false,
    });
    return;
  }

  const savedPin = storage.get(PIN_KEY);
  if (savedPin && /^\d{6}$/.test(savedPin)) start(savedPin);
  else showGate();
})();
