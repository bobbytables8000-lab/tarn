import './app.css';
import { splashDone } from './lib/splash';
import { mount } from 'svelte';
import App from './App.svelte';
import Mini from './Mini.svelte';
import { probeLayout } from './lib/layoutProbe';
import { initEasterEgg } from './lib/easter';
import { initTheme, initTransparency, initFloating } from './lib/theme';

initTheme();
initTransparency();
initFloating();

// The mini player is a second window that loads this same page with ?mini=1.
const mini = new URLSearchParams(location.search).has('mini');

mount(mini ? Mini : App, { target: document.getElementById('app')! });

if (!mini) probeLayout();
// Let the launch animation finish its draw, then reveal the app.
requestAnimationFrame(() => requestAnimationFrame(() => document.fonts.ready.then(() => splashDone(), () => splashDone())));
initEasterEgg();
