'use strict';
const assert = require('node:assert/strict');
require('./viewer-fixture/assets/probe.js');
const analyse = globalThis.PdsPlaybackProbe.analyse;
const N = 4096, rate = 48000;
function signal(f, amp) {
  const time = Float32Array.from({length:N}, (_,i) => amp*Math.sin(2*Math.PI*f*i/rate));
  const fft = new Float32Array(N/2).fill(-Infinity);
  // Deterministic analytical DFT around the expected peak, unrelated frequency and silence.
  for(let b=1;b<257;b++) {
    let x=0,y=0;
    for(let i=0;i<N;i++){const w=2*Math.PI*b*i/N; x+=time[i]*Math.cos(w); y+=time[i]*Math.sin(w);}
    const mag=Math.hypot(x,y)/N;
    fft[b] = mag>0 ? 20*Math.log10(mag) : -Infinity;
  }
  return analyse(time, fft, rate);
}
const tone=signal(997,0.2);
assert.equal(tone.hit,true); assert(Math.abs(tone.peakHz-997)<=12); assert(tone.rmsPpm>130000);
assert.equal(signal(0,0).hit,false);
assert.equal(signal(440,0.2).hit,false);
assert.equal(signal(997,0.001).hit,false);
assert.throws(()=>analyse(new Float32Array(2),new Float32Array(2),rate));
assert.throws(()=>analyse(Float32Array.from([NaN,0]),Float32Array.from([0]),rate));
console.log('Probe offline signal checks: pass (no device/test-track claim)');
