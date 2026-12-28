'use strict';

(() => {
  const $ = (id) => document.getElementById(id);

  const app = $('app');
  const video = $('screen');
  const pinBox = $('pin-box');
  const pinInput = $('pin-input');
  const rememberBox = $('remember');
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
  const sound = $('sound');
  const soundControl = $('sound-control');
  const soundButton = $('btn-sound');
  const volumeSlider = $('volume');
  const soundPrompt = $('sound-prompt');
  const presentButton = $('btn-present');
  const presentStopButton = $('btn-present-stop');
  const presentingPanel = $('presenting');
  const presentingDetail = $('presenting-detail');

  // The phone serves this page itself, or the desktop app opens it from its own files and names the phone in
  // the query string: ?host=address:port&id=phone-id&name=Phone+name&desktop=1
  const params = new URLSearchParams(location.search);
  const hostParam = params.get('host');
  const remoteHost = hostParam && /^(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]+)(:\d{1,5})?$/.test(hostParam) ? hostParam : null;
  const target = remoteHost || location.host;

  const PIN_LENGTH = 6;
  const phoneKey = params.get('id') || target;
  // Kept only by pages from before saved PCs; traded for a key on the next connection.
  const PIN_KEY = `lumen.pin.${phoneKey}`;
  // The key the phone gives a saved PC, sent instead of the PIN. The desktop app reads these to tell which
  // phones are saved, with the phone's name beside each.
  const SAVED_KEY = `lumen.key.${phoneKey}`;
  const SAVED_NAME_KEY = `lumen.name.${phoneKey}`;
  const REMEMBER_KEY = 'lumen.remember';
  // This PC's own lasting ID, so a phone that saves it again replaces its old entry.
  const PC_ID_KEY = 'lumen.pc';
  const STATS_KEY = 'lumen.stats';
  const VOLUME_KEY = 'lumen.volume';
  const MUTED_KEY = 'lumen.muted';
  // How the phone names this computer when it shows its screen.
  const PC_NAME = 'Your PC';

  const storage = {
    get(key) { try { return localStorage.getItem(key); } catch { return null; } },
    set(key, value) { try { localStorage.setItem(key, value); } catch { /* private mode */ } },
    remove(key) { try { localStorage.removeItem(key); } catch { /* private mode */ } },
  };

  const state = {
    pin: null,
    // Set while this PC is saved on the phone.
    key: null,
    remember: true,
    ws: null,
    // Sends a message to the phone, encrypted; there once both have proven who they are.
    say: null,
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
    muted: false,
    // The video slot the phone receives on, once this page may send its screen there.
    presentTransceiver: null,
    presentTrack: null,
    presentStarting: false,
  };

  const changePinButton = {
    get label() {
      return state.key ? 'Forget this phone' : 'Use a different PIN';
    },
    action: () => {
      const wasSaved = Boolean(state.key);
      forgetCredentials();
      showGate(wasSaved ? 'This PC forgot your phone. Type the PIN to connect again.' : '');
    },
  };

  function forgetCredentials() {
    state.key = null;
    state.pin = null;
    storage.remove(SAVED_KEY);
    storage.remove(SAVED_NAME_KEY);
    storage.remove(PIN_KEY);
  }

  // How the phone lists this PC: the computer's name when the desktop app gives one, else browser and system.
  function pcName() {
    const given = (params.get('pc') || '').trim();
    if (given) return given.slice(0, 48);
    const ua = navigator.userAgent;
    const browser = /Edg\//.test(ua) ? 'Edge'
      : /OPR\//.test(ua) ? 'Opera'
      : /Firefox\//.test(ua) ? 'Firefox'
      : /Chrome\//.test(ua) ? 'Chrome'
      : /Safari\//.test(ua) ? 'Safari'
      : 'Browser';
    const system = /iPhone|iPad/.test(ua) ? 'iOS'
      : /Android/.test(ua) ? 'Android'
      : /Windows/.test(ua) ? 'Windows'
      : /Macintosh|Mac OS X/.test(ua) ? 'Mac'
      : /CrOS/.test(ua) ? 'ChromeOS'
      : /Linux/.test(ua) ? 'Linux'
      : '';
    return system ? `${browser} on ${system}` : browser;
  }

  function pcId() {
    let id = storage.get(PC_ID_KEY);
    if (!id || !/^[A-Za-z0-9_-]{16,64}$/.test(id)) {
      id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, '0')).join('');
      storage.set(PC_ID_KEY, id);
    }
    return id;
  }

  // ---------------------------------------------------------------- views

  function setView(view) {
    app.dataset.view = view;
    if (view !== 'gate') setChecking(false);
    if (view !== 'live') {
      app.classList.remove('idle');
      stopStats();
    }
    syncControl();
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
    state.key = null;
    state.remember = rememberBox.checked;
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
      const scheme = !remoteHost && location.protocol === 'https:' ? 'wss' : 'ws';
      ws = new WebSocket(`${scheme}://${target}/signal`);
    } catch (error) {
      console.warn('PhoneDeskSync: could not open the signaling socket', error);
      onConnectionLost();
      return;
    }
    state.ws = ws;
    // A phone that is off the network can take a long time to refuse; give up early and retry.
    state.connectTimer = setTimeout(() => {
      if (generation === state.generation && !state.hadWelcome) ws.close();
    }, 8000);

    let chain = Promise.resolve();
    state.say = null;
    // The phone and this page first prove to each other that they know the saved key or the PIN; see secure.js.
    LumenSecure.connect(ws, state.key ? { key: state.key } : { pin: state.pin }, (message) => {
      if (generation !== state.generation) return;
      // Recorded at once: the socket can close before queued messages are handled.
      if (message.type === 'bye') {
        state.stopReason = message.reason || 'bye';
        return;
      }
      chain = chain
        .then(() => handleMessage(message, generation))
        .catch((error) => {
          console.warn('PhoneDeskSync:', error);
          if (generation === state.generation) reconnectSoon();
        });
    }).then((say) => {
      if (generation !== state.generation) return;
      state.say = say;
      send(state.key || !state.remember ? { type: 'hello' } : { type: 'hello', remember: true, name: pcName(), pc: pcId() });
    }, (error) => {
      if (generation !== state.generation) return;
      if (error instanceof LumenSecure.Refusal) handleRefusal(error);
      else console.warn('PhoneDeskSync:', error);
    });
    ws.addEventListener('close', () => {
      if (generation !== state.generation) return;
      state.ws = null;
      onConnectionLost();
    });
  }

  function send(message) {
    const ws = state.ws;
    if (ws && ws.readyState === WebSocket.OPEN && state.say) state.say(message);
  }

  async function handleMessage(message, generation) {
    switch (message.type) {
      case 'welcome': {
        state.hadWelcome = true;
        state.retryDelay = 1000;
        clearTimeout(state.connectTimer);
        const name = typeof message.device === 'string' && message.device ? message.device : 'Phone';
        rememberCredentials(message, name);
        deviceName.textContent = name;
        document.title = `${name} · PhoneDeskSync`;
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
        await acceptOffer(message.sdp, message.presentMid, generation);
        break;
      case 'present':
        // The phone closed this PC's screen.
        if (message.on === false && state.presentTrack) {
          stopPresenting(false);
          toast('Your phone stopped showing this PC');
        }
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
            console.debug('PhoneDeskSync: ICE candidate ignored', error);
          }
        }
        break;
      case 'error':
        // Anything else is temporary: the socket closes next and the page reconnects.
        if (message.code === 'busy') showBusy();
        break;
      default:
        break;
    }
  }

  function rememberCredentials(welcome, name) {
    if (typeof welcome.key === 'string' && /^[0-9a-f]{64}$/.test(welcome.key)) {
      const isNew = welcome.key !== state.key;
      state.key = welcome.key;
      storage.set(SAVED_KEY, welcome.key);
      storage.remove(PIN_KEY);
      if (isNew) toast('This PC is saved. It connects by itself from now on');
    } else if (state.key) {
      // Already saved: nothing to keep but the phone's current name.
    } else {
      storage.remove(PIN_KEY);
    }
    if (state.key) storage.set(SAVED_NAME_KEY, name.slice(0, 60));
  }

  // The phone, or this page, went no further than the handshake.
  function handleRefusal({ code, retryAfter }) {
    switch (code) {
      case 'unknown-pc':
      case 'bad-proof':
        forgetCredentials();
        showGate('Your phone no longer knows this PC. Type the PIN to connect again.');
        break;
      case 'bad-pin':
        forgetCredentials();
        showGate('That PIN is not right. Check the PIN in the PhoneDeskSync app on your phone.', true);
        break;
      case 'locked':
        forgetCredentials();
        showGate('', true);
        lockGate(retryAfter || 60);
        break;
      case 'impostor':
        giveUp('This isn’t your phone', 'What answers at this address couldn’t prove that it is your phone. Nothing was shown to it.');
        break;
      case 'version':
      case 'outdated':
        giveUp('Reload this page', 'This page and the PhoneDeskSync app on your phone don’t fit together. Reload the page, and update PhoneDeskSync on the phone.');
        break;
      default:
        // Temporary problem; the socket closes next and the page reconnects.
        break;
    }
  }

  function showBusy() {
    giveUp('Too many viewers', 'Up to 4 browsers can watch at the same time. Close another viewer and try again.');
  }

  // Says what is wrong, and leaves it to the person when to try again.
  function giveUp(title, detail) {
    state.halted = true;
    teardown();
    showStatus({ title, detail, spinner: false, primary: { label: 'Try again', action: () => start(state.pin) }, secondary: changePinButton });
  }

  async function acceptOffer(sdp, presentMid, generation) {
    const pc = createPeer(generation);
    await pc.setRemoteDescription({ type: 'offer', sdp });
    if (generation !== state.generation) return;
    const presentSlot = findPresentSlot(pc, presentMid);
    const answer = await pc.createAnswer();
    await pc.setLocalDescription(answer);
    if (generation !== state.generation) return;
    state.presentTransceiver = presentSlot;
    syncPresenting();
    send({ type: 'answer', sdp: withStereoSound(pc.localDescription.sdp) });
  }

  // The phone offers one video slot that it only receives on. Answering it as "send" right away lets this page
  // start sending its screen later without another offer and answer.
  function findPresentSlot(pc, mid) {
    if (typeof mid !== 'string' || !canPresent()) return null;
    const transceiver = pc.getTransceivers().find((candidate) => candidate.mid === mid);
    if (!transceiver) return null;
    try {
      transceiver.direction = 'sendonly';
    } catch (error) {
      console.debug('PhoneDeskSync: cannot send to the phone', error);
      return null;
    }
    preferH264(transceiver);
    return transceiver;
  }

  // Phones decode H.264 in hardware; other codecs stay as fallbacks.
  function preferH264(transceiver) {
    if (typeof transceiver.setCodecPreferences !== 'function' || !window.RTCRtpReceiver || !RTCRtpReceiver.getCapabilities) return;
    const capabilities = RTCRtpReceiver.getCapabilities('video');
    if (!capabilities) return;
    const rank = (codec) => {
      if (!/\/h264$/i.test(codec.mimeType)) return 2;
      return /packetization-mode=1/.test(codec.sdpFmtpLine || '') ? 0 : 1;
    };
    try {
      transceiver.setCodecPreferences(capabilities.codecs.slice().sort((a, b) => rank(a) - rank(b)));
    } catch (error) {
      console.debug('PhoneDeskSync: codec order unchanged', error);
    }
  }

  // Asks the phone for stereo Opus at a bitrate fit for music. Only the copy sent to the phone changes: these
  // parameters tell the sender what this page can play.
  function withStereoSound(sdp) {
    const match = /a=rtpmap:(\d+) opus\/48000\/2/i.exec(sdp);
    if (!match) return sdp;
    const payload = match[1];
    return sdp.replace(new RegExp(`a=fmtp:${payload} ([^\\r\\n]*)`), (_line, fmtp) => {
      const kept = fmtp.split(';').map((part) => part.trim())
        .filter((part) => part && !/^(stereo|sprop-stereo|maxaveragebitrate)=/i.test(part));
      return `a=fmtp:${payload} ${kept.concat('stereo=1', 'sprop-stereo=1', 'maxaveragebitrate=128000').join(';')}`;
    });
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
      if (event.track.kind === 'audio') {
        attachSound(event.track);
        return;
      }
      const stream = (event.streams && event.streams[0]) || new MediaStream([event.track]);
      if (video.srcObject !== stream) video.srcObject = stream;
      playVideo();
    });

    pc.addEventListener('datachannel', (event) => {
      if (generation !== state.generation || event.channel.label !== 'control') return;
      attachControl(event.channel);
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
        detail: 'Start sharing again in the PhoneDeskSync app and this page reconnects by itself.',
        secondary: changePinButton,
      });
      state.retryDelay = 2000;
    } else if (!state.hadWelcome) {
      showStatus({
        title: 'Waiting for your phone',
        detail: 'Open PhoneDeskSync on your phone and tap Go live. This page connects automatically.',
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
    if (state.presentTrack) {
      stopPresenting(false);
      toast('Stopped showing this PC: the connection to the phone dropped');
    }
    state.presentTransceiver = null;
    syncPresenting();
    resetControl();
    const pc = state.pc;
    state.pc = null;
    if (pc) {
      try { pc.close(); } catch { /* already closed */ }
    }
    if (video.srcObject) video.srcObject = null;
    if (sound.srcObject) sound.srcObject = null;
    soundControl.hidden = true;
    soundPrompt.hidden = true;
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
        if (ws.readyState === WebSocket.OPEN && state.say) state.say({ type: 'bye' });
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

  // Puts the controls next to the picture instead of over it: in a column on its right or a row below it,
  // whichever leaves the picture larger. They float over it only when neither fits, and in full screen also
  // when a strip would make the picture smaller.
  function dockControls() {
    let dock = null;
    let compact = false;
    const { videoWidth, videoHeight } = video;
    if (app.dataset.view === 'live' && videoWidth && videoHeight) {
      const style = getComputedStyle(app);
      const strip = parseFloat(style.getPropertyValue('--strip'));
      const width = app.clientWidth;
      const height = app.clientHeight - parseFloat(style.getPropertyValue('--title'));
      const scale = (w, h) => Math.min(w / videoWidth, h / videoHeight);
      const buttons = [...app.querySelectorAll('.toolbar .icon-btn, .keys .icon-btn')]
        .filter((button) => button.offsetParent).length;
      // The strip's length with buttons of this size: 2 px between them, and the rules and the live dot.
      const length = (size) => buttons * (size + 2) + 64;
      const full = scale(width, height) * 0.995;
      const best = [
        { name: 'side', room: height, scale: scale(width - strip, height) },
        { name: 'bottom', room: width, scale: scale(width, height - strip) },
      ]
        .filter((place) => place.room >= length(32) && (!isFullscreen() || place.scale >= full))
        .sort((a, b) => b.scale - a.scale)[0];
      if (best) {
        dock = best.name;
        compact = best.room < length(40);
        app.style.setProperty('--aspect', String(videoWidth / videoHeight));
      }
    }
    app.classList.toggle('docked', Boolean(dock));
    app.classList.toggle('compact', compact);
    if (dock) app.dataset.dock = dock;
    else delete app.dataset.dock;
  }

  window.addEventListener('resize', dockControls);
  video.addEventListener('resize', dockControls);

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
      console.debug('PhoneDeskSync: full screen unavailable', error);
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
    dockControls();
  }

  document.addEventListener('fullscreenchange', syncFullscreen);
  document.addEventListener('webkitfullscreenchange', syncFullscreen);
  // While controlling, a double click is a double tap on the phone.
  video.addEventListener('dblclick', () => {
    if (!controlling()) toggleFullscreen();
  });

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
      link.download = `phonedesksync-${timestamp()}.png`;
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

  // ---------------------------------------------------------------- phone sound

  // The phone's sound plays from its own element, so the video can stay muted and start without a click.
  function attachSound(track) {
    sound.srcObject = new MediaStream([track]);
    soundControl.hidden = false;
    dockControls();
    applyVolume();
    playSound();
  }

  function playSound() {
    if (!sound.srcObject) return;
    const promise = sound.play();
    if (!promise || typeof promise.then !== 'function') return;
    promise.then(
      () => { soundPrompt.hidden = true; },
      (error) => {
        // Browsers keep new pages quiet until the first click.
        if (error && error.name === 'NotAllowedError') soundPrompt.hidden = false;
      },
    );
  }

  function applyVolume() {
    const level = Number(volumeSlider.value) / 100;
    sound.volume = level;
    sound.muted = state.muted;
    const silent = state.muted || level === 0;
    soundControl.classList.toggle('muted', silent);
    soundButton.setAttribute('aria-pressed', String(silent));
    soundButton.title = silent ? 'Unmute (M)' : 'Mute (M)';
    soundButton.setAttribute('aria-label', silent ? 'Unmute phone sound' : 'Mute phone sound');
    volumeSlider.style.setProperty('--level', `${silent ? 0 : level * 100}%`);
  }

  function toggleMute() {
    state.muted = !state.muted;
    if (!state.muted && Number(volumeSlider.value) === 0) volumeSlider.value = '60';
    storage.set(MUTED_KEY, state.muted ? '1' : '0');
    storage.set(VOLUME_KEY, volumeSlider.value);
    applyVolume();
    if (sound.paused) playSound();
  }

  volumeSlider.addEventListener('input', () => {
    if (state.muted && Number(volumeSlider.value) > 0) {
      state.muted = false;
      storage.set(MUTED_KEY, '0');
    }
    storage.set(VOLUME_KEY, volumeSlider.value);
    applyVolume();
  });
  soundButton.addEventListener('click', toggleMute);
  soundPrompt.addEventListener('click', playSound);
  document.addEventListener('pointerdown', () => {
    if (sound.srcObject && sound.paused) playSound();
  });

  // ---------------------------------------------------------------- this PC on the phone

  // Screen capture needs a secure page: the desktop app, or a browser at localhost.
  function canPresent() {
    return window.isSecureContext && Boolean(navigator.mediaDevices && navigator.mediaDevices.getDisplayMedia);
  }

  function syncPresenting() {
    presentButton.hidden = !state.presentTransceiver;
    const track = state.presentTrack;
    presentButton.setAttribute('aria-pressed', String(Boolean(track)));
    presentButton.title = track ? 'Stop showing this PC on the phone' : 'Show this PC on the phone';
    presentingPanel.hidden = !track;
    // A whole screen includes this window, so the phone's picture of it would repeat inside itself.
    const whole = Boolean(track) && surfaceOf(track) === 'monitor';
    app.classList.toggle('covering', whole);
    syncControl();
    presentingDetail.textContent = whole
      ? 'The phone shows your whole screen. Its picture is hidden here so it does not repeat itself.'
      : 'The phone shows the window you picked.';
  }

  function surfaceOf(track) {
    try {
      return track.getSettings().displaySurface || 'monitor';
    } catch {
      return 'monitor';
    }
  }

  async function togglePresenting() {
    if (state.presentTrack) {
      stopPresenting(true);
      return;
    }
    const transceiver = state.presentTransceiver;
    if (!transceiver || state.presentStarting) return;
    state.presentStarting = true;
    let stream;
    try {
      stream = await navigator.mediaDevices.getDisplayMedia({
        video: { frameRate: { ideal: 60, max: 60 }, width: { max: 2560 }, height: { max: 1440 } },
        audio: false,
        selfBrowserSurface: 'exclude',
        surfaceSwitching: 'include',
      });
    } catch (error) {
      if (error && error.name !== 'NotAllowedError' && error.name !== 'AbortError') toast('Could not capture this PC');
      return;
    } finally {
      state.presentStarting = false;
    }
    const track = stream.getVideoTracks()[0];
    // The connection can be replaced while the picker is open.
    if (!track || transceiver !== state.presentTransceiver) {
      stream.getTracks().forEach((each) => each.stop());
      return;
    }
    if ('contentHint' in track) track.contentHint = 'detail';
    try {
      await transceiver.sender.replaceTrack(track);
      await tuneSender(transceiver.sender);
    } catch (error) {
      console.warn('PhoneDeskSync: could not send this PC', error);
      track.stop();
      toast('Could not send this PC to the phone');
      return;
    }
    if (transceiver !== state.presentTransceiver) {
      track.stop();
      return;
    }
    state.presentTrack = track;
    // The browser's own "Stop sharing" button ends the track.
    track.addEventListener('ended', () => {
      if (state.presentTrack === track) stopPresenting(true);
    });
    send({ type: 'present', on: true, source: PC_NAME });
    syncPresenting();
  }

  async function tuneSender(sender) {
    const parameters = sender.getParameters();
    if (!parameters.encodings || parameters.encodings.length === 0) return;
    parameters.encodings[0].maxBitrate = 12_000_000;
    parameters.encodings[0].maxFramerate = 60;
    try {
      await sender.setParameters(parameters);
    } catch (error) {
      console.debug('PhoneDeskSync: sender limits unchanged', error);
    }
  }

  function stopPresenting(tellPhone) {
    const track = state.presentTrack;
    state.presentTrack = null;
    if (track) track.stop();
    const transceiver = state.presentTransceiver;
    if (transceiver && state.pc) transceiver.sender.replaceTrack(null).catch(() => { /* connection closing */ });
    if (tellPhone && track) send({ type: 'present', on: false });
    syncPresenting();
  }

  presentButton.addEventListener('click', togglePresenting);
  presentStopButton.addEventListener('click', () => stopPresenting(true));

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

  // ---------------------------------------------------------------- control of the phone

  // The phone opens a "control" data channel on every connection and says over it whether it may be controlled:
  // "on", "off" (turned off in Lumen) or "setup" (Lumen's accessibility service is not on yet). Positions are
  // sent as parts of the picture, 0 to 1 across and down, so they match whatever size the window has.
  const CONTROL_KEY = 'lumen.control';
  const CONTROL_HINT_KEY = 'lumen.control.hint';
  const controlButton = $('btn-control');
  const keysPanel = $('keys');
  const typeButton = $('btn-type');
  const typeSink = $('type-sink');

  const control = {
    channel: null,
    phone: null,
    wanted: storage.get(CONTROL_KEY) !== '0',
    typing: false,
    // The pointer pressing on the phone, and its latest place.
    pointer: null,
    last: null,
    moveFrame: 0,
    wheel: { dx: 0, dy: 0, x: 0.5, y: 0.5, timer: 0 },
  };

  function controlling() {
    const channel = control.channel;
    return control.wanted && control.phone === 'on' && Boolean(channel) && channel.readyState === 'open' &&
      app.dataset.view === 'live' && !app.classList.contains('covering');
  }

  function syncControl() {
    const active = controlling();
    if (!active) {
      releasePointer();
      if (control.typing) setTyping(false);
    }
    app.classList.toggle('controlling', active);
    controlButton.hidden = !control.phone;
    controlButton.setAttribute('aria-pressed', String(active));
    const label = active ? 'Stop controlling the phone' : 'Control the phone';
    controlButton.title = label;
    controlButton.setAttribute('aria-label', label);
    dockControls();
  }

  function attachControl(channel) {
    control.channel = channel;
    channel.addEventListener('open', syncControl);
    channel.addEventListener('message', (event) => {
      if (channel !== control.channel || typeof event.data !== 'string') return;
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      if (message.type === 'control' && ['on', 'off', 'setup'].includes(message.state)) {
        const before = control.phone;
        control.phone = message.state;
        syncControl();
        if (before === 'on' && message.state !== 'on' && control.wanted) {
          toast('Control was turned off on the phone');
        } else if (controlling() && storage.get(CONTROL_HINT_KEY) !== '1') {
          storage.set(CONTROL_HINT_KEY, '1');
          toast('Clicks, scrolling and keys now go to the phone');
        }
      } else if (message.type === 'notice') {
        if (message.code === 'password') toast('For your safety, type passwords on the phone itself');
        else if (message.code === 'no_field') toast('Tap a text box on the phone first');
        else if (message.code === 'hidden') toast('Open the shared app on the phone to go on');
        else if (message.code === 'partly') toast('Let the app fill the phone’s screen to control it');
      }
    });
    channel.addEventListener('close', () => {
      if (channel !== control.channel) return;
      control.channel = null;
      control.phone = null;
      syncControl();
    });
  }

  function resetControl() {
    releasePointer();
    clearTimeout(control.wheel.timer);
    control.wheel.timer = 0;
    control.wheel.dx = 0;
    control.wheel.dy = 0;
    control.channel = null;
    control.phone = null;
    syncControl();
  }

  // Moves and scrolls may be dropped when the link is slow; presses, lifts and keys never are.
  function sendControl(message, droppable) {
    const channel = control.channel;
    if (!channel || channel.readyState !== 'open') return false;
    if (droppable && channel.bufferedAmount > 64 * 1024) return false;
    try {
      channel.send(JSON.stringify(message));
      return true;
    } catch {
      return false;
    }
  }

  // Where the picture sits inside the video element: object-fit: contain leaves bars beside or above it.
  function pictureRect() {
    const box = video.getBoundingClientRect();
    const width = video.videoWidth;
    const height = video.videoHeight;
    if (!width || !height || !box.width || !box.height) return null;
    const scale = Math.min(box.width / width, box.height / height);
    const shownWidth = width * scale;
    const shownHeight = height * scale;
    return {
      left: box.left + (box.width - shownWidth) / 2,
      top: box.top + (box.height - shownHeight) / 2,
      width: shownWidth,
      height: shownHeight,
    };
  }

  // A pointer's place on the picture, or null off it unless it is kept on the nearest edge.
  function placeOf(event, rect, keepOn) {
    const x = (event.clientX - rect.left) / rect.width;
    const y = (event.clientY - rect.top) / rect.height;
    if (!keepOn && (x < 0 || x > 1 || y < 0 || y > 1)) return null;
    return { x: Math.min(1, Math.max(0, x)), y: Math.min(1, Math.max(0, y)) };
  }

  const fine = (value) => Math.round(value * 100000) / 100000;

  function pressKey(key) {
    if (controlling()) sendControl({ type: 'key', key });
  }

  // The left button (or a finger or pen) touches the phone; right is Back, middle is Home, the mouse's own
  // back button is Back too.
  video.addEventListener('pointerdown', (event) => {
    if (!controlling()) return;
    if (event.pointerType === 'mouse' && event.button !== 0) {
      const key = event.button === 1 ? 'home' : event.button === 2 || event.button === 3 ? 'back' : null;
      if (key) pressKey(key);
      return;
    }
    if (control.pointer !== null) return;
    const rect = pictureRect();
    const place = rect && placeOf(event, rect, false);
    if (!place) return;
    control.pointer = event.pointerId;
    control.last = place;
    try {
      video.setPointerCapture(event.pointerId);
    } catch { /* the pointer already left */ }
    sendControl({ type: 'touch', action: 'down', x: fine(place.x), y: fine(place.y) });
  });

  video.addEventListener('pointermove', (event) => {
    if (event.pointerId !== control.pointer) return;
    const rect = pictureRect();
    if (!rect) return;
    control.last = placeOf(event, rect, true);
    // One move per frame is all the phone can show.
    if (!control.moveFrame) control.moveFrame = requestAnimationFrame(sendMove);
  });

  function sendMove() {
    control.moveFrame = 0;
    const place = control.last;
    if (control.pointer === null || !place) return;
    sendControl({ type: 'touch', action: 'move', x: fine(place.x), y: fine(place.y) }, true);
  }

  function endPointer(event, action) {
    if (event.pointerId !== control.pointer) return;
    const rect = pictureRect();
    finishPointer(action, (rect && placeOf(event, rect, true)) || control.last);
  }

  function finishPointer(action, place) {
    cancelAnimationFrame(control.moveFrame);
    control.moveFrame = 0;
    control.pointer = null;
    control.last = null;
    const message = { type: 'touch', action };
    if (place) {
      message.x = fine(place.x);
      message.y = fine(place.y);
    }
    sendControl(message);
  }

  function releasePointer() {
    const id = control.pointer;
    if (id === null) return;
    finishPointer('cancel', control.last);
    try {
      video.releasePointerCapture(id);
    } catch { /* already released */ }
  }

  video.addEventListener('pointerup', (event) => endPointer(event, 'up'));
  video.addEventListener('pointercancel', (event) => endPointer(event, 'cancel'));
  video.addEventListener('lostpointercapture', (event) => {
    if (event.pointerId === control.pointer) finishPointer('up', control.last);
  });
  // No text selection, focus change, middle-button scrolling, menu or page history while controlling.
  video.addEventListener('mousedown', (event) => {
    if (controlling()) event.preventDefault();
  });
  video.addEventListener('mouseup', (event) => {
    if (controlling() && event.button > 2) event.preventDefault();
  });
  video.addEventListener('contextmenu', (event) => {
    if (controlling()) event.preventDefault();
  });

  // The wheel scrolls what is under the pointer, by as much as it would scroll this picture.
  video.addEventListener('wheel', (event) => {
    if (!controlling() || event.ctrlKey) return;
    const rect = pictureRect();
    const place = rect && placeOf(event, rect, false);
    if (!place) return;
    event.preventDefault();
    const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.height : 1;
    let dx = event.deltaX * unit;
    let dy = event.deltaY * unit;
    if (event.shiftKey && !dx) {
      dx = dy;
      dy = 0;
    }
    const wheel = control.wheel;
    wheel.dx += dx / rect.width;
    wheel.dy += dy / rect.height;
    wheel.x = place.x;
    wheel.y = place.y;
    if (!wheel.timer) wheel.timer = setTimeout(sendWheel, 50);
  }, { passive: false });

  function sendWheel() {
    const wheel = control.wheel;
    wheel.timer = 0;
    if (!wheel.dx && !wheel.dy) return;
    const limit = (value) => fine(Math.max(-4, Math.min(4, value)));
    sendControl({ type: 'scroll', x: fine(wheel.x), y: fine(wheel.y), dx: limit(wheel.dx), dy: limit(wheel.dy) }, true);
    wheel.dx = 0;
    wheel.dy = 0;
  }

  controlButton.addEventListener('click', () => {
    if (control.phone === 'setup') {
      toast('To control the phone, open PhoneDeskSync’s settings on it and set up Control from your PC');
      return;
    }
    if (control.phone === 'off') {
      toast('Control is off on the phone. Turn it on under Control in PhoneDeskSync.');
      return;
    }
    if (app.classList.contains('covering')) {
      toast('Stop showing this PC to control the phone');
      return;
    }
    control.wanted = !controlling();
    storage.set(CONTROL_KEY, control.wanted ? '1' : '0');
    syncControl();
    toast(control.wanted ? 'Clicks, scrolling and keys now go to the phone' : 'Stopped controlling the phone');
  });

  // The rail's buttons keep the keyboard where it was, so typing carries on after pressing Back.
  keysPanel.addEventListener('mousedown', (event) => event.preventDefault());
  keysPanel.addEventListener('click', (event) => {
    const button = event.target.closest('button[data-key]');
    if (button) pressKey(button.dataset.key);
  });
  keysPanel.addEventListener('mouseenter', () => {
    toolbarHovered = true;
    app.classList.remove('idle');
  });
  keysPanel.addEventListener('mouseleave', () => {
    toolbarHovered = false;
    poke();
  });
  typeButton.addEventListener('click', () => setTyping(!control.typing));

  // Typing: keys land in a hidden text box first, so dead keys (´ then e), input methods and pasting work,
  // and whatever they produce goes to the phone's focused text box.
  function setTyping(on) {
    if (on && !controlling()) return;
    control.typing = on;
    typeButton.setAttribute('aria-pressed', String(on));
    typeButton.title = on ? 'Stop typing on the phone (Esc)' : 'Type on the phone (K)';
    typeSink.value = '';
    if (on) {
      typeSink.focus({ preventScroll: true });
      toast('Typing goes to the phone. Press Esc to stop.');
    } else if (document.activeElement === typeSink) {
      typeSink.blur();
    }
  }

  function sendTyped() {
    const text = typeSink.value;
    typeSink.value = '';
    if (text && control.typing) sendControl({ type: 'text', text: text.slice(0, 2000) });
  }

  // The keys that edit rather than type, by what the phone calls them. With Shift they select, with Ctrl they go by words.
  const EDIT_KEYS = {
    Backspace: 'backspace', Delete: 'delete', Tab: 'tab', Home: 'line_start', End: 'line_end',
    ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down',
  };
  const CTRL_KEYS = { a: 'select_all', c: 'copy', x: 'cut' };

  typeSink.addEventListener('keydown', (event) => {
    if (!control.typing || event.isComposing || event.keyCode === 229) return;
    switch (event.key) {
      case 'Escape':
        event.preventDefault();
        setTyping(false);
        break;
      case 'Enter':
        event.preventDefault();
        if (event.shiftKey) sendControl({ type: 'text', text: '\n' });
        else pressKey('enter');
        break;
      default: {
        if (event.altKey) break;
        const ctrl = event.ctrlKey || event.metaKey;
        const key = EDIT_KEYS[event.key] || (ctrl && CTRL_KEYS[event.key.toLowerCase()]);
        if (!key) break;
        event.preventDefault();
        const message = { type: 'key', key };
        if (event.shiftKey) message.shift = true;
        if (ctrl) message.ctrl = true;
        sendControl(message);
        break;
      }
    }
  });
  typeSink.addEventListener('input', (event) => {
    if (!event.isComposing) sendTyped();
  });
  typeSink.addEventListener('compositionend', sendTyped);
  typeSink.addEventListener('blur', () => {
    // Switching to another window keeps typing on; clicking elsewhere in this one ends it.
    setTimeout(() => {
      if (control.typing && document.hasFocus() && document.activeElement !== typeSink) setTyping(false);
    }, 0);
  });

  // ---------------------------------------------------------------- wiring

  statsButton.addEventListener('click', () => setStatsVisible(statsPanel.hidden));
  shotButton.addEventListener('click', saveScreenshot);
  pipButton.addEventListener('click', togglePictureInPicture);
  fullscreenButton.addEventListener('click', toggleFullscreen);
  disconnectButton.addEventListener('click', disconnect);
  if (!document.pictureInPictureEnabled) pipButton.hidden = true;

  document.addEventListener('keydown', (event) => {
    // Keys typed for the phone are not shortcuts.
    if (event.target === typeSink) return;
    if (app.dataset.view !== 'live' || event.ctrlKey || event.metaKey || event.altKey) return;
    poke();
    switch (event.key.toLowerCase()) {
      case 'k': if (controlling()) { event.preventDefault(); setTyping(true); } break;
      case 'f': event.preventDefault(); toggleFullscreen(); break;
      case 's': event.preventDefault(); setStatsVisible(statsPanel.hidden); break;
      case 'p': if (!pipButton.hidden) { event.preventDefault(); togglePictureInPicture(); } break;
      case 'c': event.preventDefault(); saveScreenshot(); break;
      case 'm': if (!soundControl.hidden) { event.preventDefault(); toggleMute(); } break;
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
    if (event.persisted && (state.key || state.pin)) start(state.pin);
  });

  // ---------------------------------------------------------------- start

  const statsWanted = storage.get(STATS_KEY) === '1';
  statsPanel.hidden = !statsWanted;
  statsButton.setAttribute('aria-pressed', String(statsWanted));

  const savedVolume = Number(storage.get(VOLUME_KEY));
  if (storage.get(VOLUME_KEY) !== null && savedVolume >= 0 && savedVolume <= 100) volumeSlider.value = String(savedVolume);
  state.muted = storage.get(MUTED_KEY) === '1';
  applyVolume();

  const givenName = params.get('name');
  if (givenName) {
    deviceName.textContent = givenName.slice(0, 60);
    document.title = `${deviceName.textContent} · PhoneDeskSync`;
  }

  // The desktop app adds its own window controls on top of this page.
  if (params.get('desktop') === '1') {
    const script = document.createElement('script');
    script.src = 'desktop.js';
    document.head.append(script);
  }

  if (typeof RTCPeerConnection !== 'function') {
    state.halted = true;
    showStatus({
      title: 'Browser not supported',
      detail: 'Open this page in a current version of Chrome, Edge, Firefox or Safari.',
      spinner: false,
    });
    return;
  }

  rememberBox.checked = storage.get(REMEMBER_KEY) !== '0';
  // A click on the box hands the keyboard back to the PIN; a keyboard user keeps their place.
  let rememberClicked = false;
  rememberBox.closest('label').addEventListener('pointerdown', () => { rememberClicked = true; });
  rememberBox.addEventListener('change', () => {
    storage.set(REMEMBER_KEY, rememberBox.checked ? '1' : '0');
    if (rememberClicked && pinInput.value.length < PIN_LENGTH) focusPin();
    rememberClicked = false;
  });

  const savedKey = storage.get(SAVED_KEY);
  const savedPin = storage.get(PIN_KEY);
  if (savedKey && /^[0-9a-f]{64}$/.test(savedKey)) {
    state.key = savedKey;
    start(null);
  } else if (savedPin && /^\d{6}$/.test(savedPin)) {
    // Kept by an earlier version: connect with it once more and, with Remember on, trade it for a key.
    state.remember = rememberBox.checked;
    start(savedPin);
  } else {
    showGate();
  }
})();
