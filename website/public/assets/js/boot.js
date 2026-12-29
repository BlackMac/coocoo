// Runs before the first paint, so the page has its final height from the start: with `live` the scenes
// are tall and world.js draws them, without it they show still pictures.
(() => {
  const root = document.documentElement;
  root.classList.add('js');
  // Links to parts of the homepage as it was until December 2026.
  if (location.pathname === '/') {
    const moved = {
      gain: '#app', real: '/good-to-know#cost', free: '#line', forum: '#team', night: '#fleet', improve: '/good-to-know#improver',
      after: '/good-to-know#merge', facts: '/good-to-know', start: '/setup',
    }[location.hash.slice(1)];
    if (moved) location.replace(moved);
  }
  const forced = /[?&]3d\b/.test(location.search); // also with a slow or software renderer, for tests
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches || (navigator.connection && navigator.connection.saveData);
  if (calm || !document.currentScript.dataset.world) return;
  try {
    const gl = document.createElement('canvas').getContext('webgl2', { failIfMajorPerformanceCaveat: !forced });
    if (!gl) return;
    gl.getExtension('WEBGL_lose_context')?.loseContext();
    root.classList.add('live');
  } catch { /* the still pictures stay */ }
})();
