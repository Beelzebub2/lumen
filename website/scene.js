// The phone and its window on the front page show the same screen: drag either and both follow. Until someone does, a
// pointer in the PC's window swipes now and then.
(() => {
  'use strict';

  const scene = document.querySelector('[data-scene]');
  if (!scene || !window.PointerEvent) return;
  const LAST = 2;
  const hand = scene.querySelector('.hand');
  const viewer = hand.closest('[data-screen]');
  let page = 1;
  let touched = false;

  function show(value) {
    scene.style.setProperty('--page', String(value));
  }

  for (const screen of scene.querySelectorAll('[data-screen]')) {
    let from = 0;
    let moved = 0;
    let speed = 0;
    let last = null;

    screen.addEventListener('pointerdown', (event) => {
      if (event.button !== 0) return;
      stop();
      from = event.clientX;
      moved = 0;
      speed = 0;
      last = { x: event.clientX, at: event.timeStamp };
      screen.setPointerCapture(event.pointerId);
      scene.classList.add('is-dragging');
    });
    screen.addEventListener('pointermove', (event) => {
      if (!last) return;
      const wide = screen.getBoundingClientRect().width;
      moved = (event.clientX - from) / wide;
      const gone = Math.max(1, event.timeStamp - last.at);
      speed = 0.6 * speed + 0.4 * ((event.clientX - last.x) / wide / gone);
      last = { x: event.clientX, at: event.timeStamp };
      const to = page - moved;
      // Past the first and last page it gives a little and comes back.
      const over = to < 0 ? to : Math.max(0, to - LAST);
      show(to - over * 0.7);
    });
    const release = () => {
      if (!last) return;
      last = null;
      scene.classList.remove('is-dragging');
      const swipe = Math.abs(speed) > 0.0006 ? Math.sign(speed) : 0;
      const step = Math.abs(moved) > 0.5 ? Math.sign(moved) : (swipe === Math.sign(moved) ? swipe : 0);
      page = Math.min(LAST, Math.max(0, page - step));
      show(page);
    };
    screen.addEventListener('pointerup', release);
    screen.addEventListener('pointercancel', release);
  }

  // The same with the arrow keys, on the phone.
  const phone = scene.querySelector('.scene-phone [data-screen]');
  const NAMES = ['Photos', 'Home screen', 'Music'];
  phone.tabIndex = 0;
  phone.setAttribute('role', 'slider');
  phone.setAttribute('aria-label', 'The phone’s screen, shown on the PC too');
  phone.setAttribute('aria-valuemin', '1');
  phone.setAttribute('aria-valuemax', '3');
  const announce = () => {
    phone.setAttribute('aria-valuenow', String(page + 1));
    phone.setAttribute('aria-valuetext', NAMES[page]);
  };
  announce();
  phone.addEventListener('pointerup', announce);
  phone.addEventListener('keydown', (event) => {
    const step = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    stop();
    page = Math.min(LAST, Math.max(0, page + step));
    show(page);
    announce();
  });
  scene.classList.add('is-live');

  // ---------- The pointer that swipes by itself ----------
  const calm = window.matchMedia('(prefers-reduced-motion: reduce)');
  const EASE = 'cubic-bezier(0.16, 1, 0.3, 1)';
  let visible = false;
  let timer = 0;
  let playing = null;
  let step = 1;

  function stop() {
    touched = true;
    clearTimeout(timer);
    if (playing) playing.cancel();
    playing = null;
  }

  function later(wait) {
    clearTimeout(timer);
    if (!touched && visible && !calm.matches && !document.hidden) timer = setTimeout(swipe, wait);
  }

  function swipe() {
    if (page + step > LAST || page + step < 0) step = -step;
    const { width, height } = viewer.getBoundingClientRect();
    const at = (x, y, size) => `translate(${x * width}px, ${y * height}px) scale(${size})`;
    const [start, end] = step > 0 ? [0.74, 0.2] : [0.22, 0.72];
    playing = hand.animate([
      { offset: 0, opacity: 0, transform: at(start + 0.1, 0.72, 1), easing: EASE },
      { offset: 0.3, opacity: 1, transform: at(start, 0.56, 1), easing: 'ease-out' },
      { offset: 0.38, opacity: 1, transform: at(start, 0.56, 0.86), easing: EASE },
      { offset: 0.7, opacity: 1, transform: at(end, 0.55, 0.86), easing: 'ease-out' },
      { offset: 0.78, opacity: 1, transform: at(end, 0.55, 1), easing: 'ease-in' },
      { offset: 1, opacity: 0, transform: at(end - 0.03, 0.6, 1) },
    ], { duration: 1900 });
    timer = setTimeout(() => {
      page += step;
      show(page);
      announce();
    }, 1900 * 0.39);
    playing.onfinish = () => later(2600);
  }

  new IntersectionObserver((entries) => {
    visible = entries[entries.length - 1].isIntersecting;
    if (visible) later(1600);
    else clearTimeout(timer);
  }, { threshold: 0.5 }).observe(viewer);
  document.addEventListener('visibilitychange', () => later(1600));
  calm.addEventListener('change', () => later(1600));
})();
