// Launch animation: the Tarn mark draws itself (mountains first, then the
// water), the name settles in under it, then the app fades in.
// Importing this file starts the animation, so keep it before the heavy
// imports in main.ts; main.ts calls splashDone() once the UI is mounted.

import { initTheme } from './theme';

const MIN_MS = 1750; // shortest time the splash stays: the draw plus a short hold
const MAX_MS = 6000; // never block the app longer than this

const MOUNTAINS = 'M48.5 308.8 L153.4 183 L231.5 272.7 L331.4 144.8 L460.3 305.9';
const WATER =
  'M36 372 H62 C85 372 100 352.5 122 352.5 C146 352.5 165 384 190 384 C216 384 240 349 266 349 C293 349 312 384 338 384 C362 384 380 358.5 402 358.5 C424 358.5 436 372 456 372 H476';

// The water, its shine and the glow use the logo's own amber, never the
// accent (that follows the playing song's cover art).
const CSS = `
#tarn-splash { position: fixed; inset: 0; z-index: 2147483000; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 22px;
  background: var(--bg, #0c0b0a); color: var(--text, #f5f3f0); opacity: 1; transition: opacity .55s cubic-bezier(.4, 0, .2, 1); }
#tarn-splash::before { content: ""; position: absolute; left: 50%; top: 50%; width: min(70vmin, 560px); height: min(70vmin, 560px); transform: translate(-50%, -58%) scale(.6);
  background: radial-gradient(closest-side, rgba(211, 145, 61, .22), transparent 70%); opacity: 0; animation: tarn-glow 1.6s .35s cubic-bezier(.2, .7, .2, 1) forwards; pointer-events: none; }
#tarn-splash.out { opacity: 0; pointer-events: none; }
#tarn-splash.out .tarn-logo { transform: scale(1.06); }
#tarn-splash .tarn-logo { position: relative; width: clamp(120px, 22vmin, 190px); height: auto; overflow: visible; transition: transform .55s cubic-bezier(.4, 0, .2, 1); }
#tarn-splash .tarn-logo path { fill: none; stroke-dasharray: 1; stroke-dashoffset: 1; opacity: 0; }
#tarn-splash .m { stroke: var(--text, #f9f5ea); stroke-width: 31; stroke-linejoin: miter; stroke-miterlimit: 10;
  animation: tarn-draw .95s .15s cubic-bezier(.65, 0, .35, 1) forwards; }
#tarn-splash .w { stroke: #d3913d; stroke-width: 13.2; stroke-linecap: round;
  animation: tarn-draw .85s .5s cubic-bezier(.65, 0, .35, 1) forwards, tarn-shine .7s 1.3s ease-out; }
#tarn-splash .tarn-name { position: relative; font-size: clamp(22px, 4.2vmin, 34px); font-weight: 700; letter-spacing: .5em; padding-left: .5em; text-transform: none;
  opacity: 0; transform: translateY(8px); animation: tarn-name 0.75s 1.0s cubic-bezier(.2, .7, .2, 1) forwards; }
@keyframes tarn-draw { from { stroke-dashoffset: 1; opacity: 0; } 1% { opacity: 1; } to { stroke-dashoffset: 0; opacity: 1; } }
@keyframes tarn-shine { 0%, 100% { filter: none; } 45% { filter: drop-shadow(0 0 7px #d3913d); } }
@keyframes tarn-name { from { opacity: 0; transform: translateY(8px); letter-spacing: .9em; } to { opacity: 1; transform: none; letter-spacing: .5em; } }
@keyframes tarn-glow { to { opacity: 1; transform: translate(-50%, -58%) scale(1); } }
`;

let el: HTMLElement | null = null;
let started = 0;
let finished = false;

function show() {
  initTheme(); // colours first, so a light theme does not flash dark
  // Once per launch (a reload of the web build does not replay it), never in
  // the mini player window, never for people who asked for less motion.
  try {
    if (new URLSearchParams(location.search).has('mini')) return;
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    if (sessionStorage.getItem('tarn-splash')) return;
    sessionStorage.setItem('tarn-splash', '1');
  } catch {
    /* storage can be blocked; show it anyway */
  }
  const style = document.createElement('style');
  style.id = 'tarn-splash-style';
  style.textContent = CSS;
  document.head.appendChild(style);
  el = document.createElement('div');
  el.id = 'tarn-splash';
  el.setAttribute('aria-hidden', 'true');
  el.innerHTML =
    `<svg class="tarn-logo" viewBox="20 108 472 292" aria-hidden="true" focusable="false">` +
    `<path class="m" pathLength="1" d="${MOUNTAINS}"/><path class="w" pathLength="1" d="${WATER}"/></svg>` +
    `<div class="tarn-name">Tarn</div>`;
  document.body.appendChild(el);
  started = performance.now();
  setTimeout(() => splashDone(true), MAX_MS);
}

/** The app is on screen: let the draw finish, then fade the splash away. */
export function splashDone(force = false) {
  if (!el || finished) return;
  const wait = force ? 0 : Math.max(0, MIN_MS - (performance.now() - started));
  finished = true;
  setTimeout(() => {
    el?.classList.add('out');
    setTimeout(() => { el?.remove(); document.getElementById('tarn-splash-style')?.remove(); el = null; }, 650);
  }, wait);
}

show();
