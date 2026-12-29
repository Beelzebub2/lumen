/* Standalone test observer, never part of the production page. No waveform is retained or exported. */
(function (root) {
  'use strict';
  const TONE = 997;
  function analyse(time, fft, rate) {
    if (!time.length || fft.length * 2 !== time.length || rate < 8000 || rate > 192000) throw Error('invalid sample shape');
    let power = 0;
    for (const x of time) {
      if (!Number.isFinite(x) || Math.abs(x) > 2) throw Error('invalid sample');
      power += x * x;
    }
    let peak = -Infinity, at = 0;
    for (let b = 1; b < fft.length; b++) {
      const hz = b * rate / time.length;
      if (hz < 80 || hz > 3000) continue;
      if (Number.isFinite(fft[b]) && fft[b] > peak) { peak = fft[b]; at = hz; }
    }
    const rmsPpm = Math.round(1e6 * Math.sqrt(power / time.length));
    return {rmsPpm, peakHz: Math.round(at), hit: rmsPpm >= 5000 && Math.abs(at - TONE) <= 35};
  }
  function measure() {
    root.__pdsFixtureMetrics = {status: 'pending'};
    const element = document.getElementById('sound');
    const track = element && element.srcObject && element.srcObject.getAudioTracks()[0];
    if (!track || track.readyState !== 'live') { root.__pdsFixtureMetrics = {status: 'no-track'}; return; }
    // Observe the actual WebRTC audio track before output. Never feed audio back to the device.
    element.muted = true;
    element.volume = 0;
    let context, source, analyser, gain, timer, windows = 0, hits = 0, maxRms = 0, bestPeak = 0;
    let done = false;
    function finish(status) {
      if (done) return;
      done = true;
      clearInterval(timer);
      if (context) context.close().catch(() => {});
      root.__pdsFixtureMetrics = {status, windows, toneHits: hits, maxRmsPpm: maxRms, strongestPeakHz: bestPeak};
    }
    try {
      context = new AudioContext();
      source = context.createMediaStreamSource(new MediaStream([track]));
      analyser = context.createAnalyser();
      analyser.fftSize = 4096;
      analyser.smoothingTimeConstant = 0;
      gain = context.createGain();
      gain.gain.value = 0;
      source.connect(analyser).connect(gain).connect(context.destination);
      const time = new Float32Array(analyser.fftSize), fft = new Float32Array(analyser.frequencyBinCount);
      context.resume().then(() => {
        if (context.state !== 'running') { finish('context-not-running'); return; }
        timer = setInterval(() => {
          try {
            if (track.readyState !== 'live') { finish('track-ended'); return; }
            analyser.getFloatTimeDomainData(time);
            analyser.getFloatFrequencyData(fft);
            const sample = analyse(time, fft, context.sampleRate);
            windows += 1;
            if (sample.hit) hits += 1;
            if (sample.rmsPpm > maxRms) { maxRms = sample.rmsPpm; bestPeak = sample.peakHz; }
            if (windows === 24) finish('ok');
          } catch (_) { finish('sample-error'); }
        }, 125);
      }).catch(() => finish('context-error'));
      setTimeout(() => finish('measurement-timeout'), 6000);
    } catch (_) { finish('probe-error'); }
  }
  root.PdsPlaybackProbe = {analyse, measure};
})(typeof window !== 'undefined' ? window : globalThis);
