// coocoo.dev: the question to answer, setup tabs, copy buttons, the bar at the top. No dependencies.
(() => {
  'use strict';
  const d = document, root = d.documentElement;
  const $ = (s, r = d) => r.querySelector(s);
  const $$ = (s, r = d) => Array.from(r.querySelectorAll(s));

  // iPadOS reports a Mac user agent.
  if (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1) {
    $$('[data-download]').forEach((a) => {
      a.href = '#start';
      $('[data-download-label]', a).textContent = 'Get it on your computer';
    });
  }

  /* The bar takes the colour of the sheet it is over. */
  const sheets = $$('.sheet');
  if (sheets.length) {
    const bar = () => root.toggleAttribute('data-sheet', sheets.some((s) => { const r = s.getBoundingClientRect(); return r.top < 32 && r.bottom > 32; }));
    addEventListener('scroll', bar, { passive: true });
    bar();
  }

  /* The way on: with the world, not past it. */
  $('[data-cue]')?.addEventListener('click', (e) => {
    if (!root.classList.contains('ready')) return;
    e.preventDefault();
    const to = $(e.currentTarget.getAttribute('href'));
    to.scrollIntoView({ behavior: 'smooth' });
    to.tabIndex = -1;
    to.focus({ preventScroll: true });
  });

  /* The question: one tap, like in the app. */
  const need = $('[data-need]');
  if (need) {
    const options = $$('[role="radio"]', need), send = $('[data-send]', need), after = $('[data-after]'), again = $('[data-again]');
    let picked = options[0];
    const pick = (o, focus) => {
      picked = o;
      options.forEach((x) => { x.setAttribute('aria-checked', String(x === o)); x.tabIndex = x === o ? 0 : -1; });
      send.textContent = `Send “${o.dataset.text}”`;
      if (focus) o.focus();
    };
    options.forEach((o, i) => {
      o.addEventListener('click', () => pick(o));
      o.addEventListener('keydown', (e) => {
        const n = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
        if (n) { e.preventDefault(); pick(options[(i + n + options.length) % options.length], true); }
      });
    });
    send.addEventListener('click', () => {
      const focused = d.activeElement === send;
      need.hidden = true;
      after.hidden = false;
      $('[data-outcome]').textContent = picked.dataset.result;
      root.classList.add('answered');
      if (focused) again.focus({ preventScroll: true });
      d.dispatchEvent(new CustomEvent('coocoo:answer', { detail: picked.dataset.value }));
    });
    again.addEventListener('click', () => {
      need.hidden = false;
      after.hidden = true;
      root.classList.remove('answered');
      send.focus({ preventScroll: true });
      d.dispatchEvent(new CustomEvent('coocoo:answer', { detail: null }));
    });
  }

  /* Setup tabs */
  const tabs = $$('[role="tab"]');
  const select = (tab, focus) => {
    tabs.forEach((t) => {
      const on = t === tab;
      t.setAttribute('aria-selected', String(on));
      t.tabIndex = on ? 0 : -1;
      d.getElementById(t.getAttribute('aria-controls')).hidden = !on;
    });
    if (focus) tab.focus();
  };
  if (tabs.length) select(tabs[0]);
  tabs.forEach((t, i) => {
    t.addEventListener('click', () => select(t));
    t.addEventListener('keydown', (e) => {
      const n = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (n) { e.preventDefault(); select(tabs[(i + n + tabs.length) % tabs.length], true); }
    });
  });
  $$('[data-copy]').forEach((btn) => btn.addEventListener('click', async () => {
    const text = $$('[data-cmd]', btn.parentElement).map((c) => c.textContent).join('\n');
    try {
      await navigator.clipboard.writeText(text);
      btn.textContent = 'Copied';
    } catch {
      btn.textContent = 'Select the text to copy it';
    }
    setTimeout(() => { btn.textContent = 'Copy'; }, 1600);
  }));
})();
