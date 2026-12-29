// HTML drafts (mocks agents attach to a card) are somebody else's pages: they run, but reach nothing
// outside themselves. Shown by components/DraftFrame.svelte only.

/** What a draft tells its frame when something of it was blocked. */
export const DRAFT_BLOCKED = 'draft:blocked';

/** Inline code and what the draft carries itself. */
const POLICY = "default-src data: blob: 'unsafe-inline' 'unsafe-eval'; object-src 'none'; base-uri 'none'; form-action 'none'";

/** Runs before the draft's own scripts and leaves no trace in its DOM. No barrier, that is the policy's part:
 *  - says when something was blocked;
 *  - a link would replace the draft with the browser's error page. One within the draft (`#…`) scrolls,
 *    which it does not by itself in a `srcdoc` (its address counts from the app's);
 *  - files dropped on it would open instead of it, or of Coocoo;
 *  - some browsers crash on WebRTC where connections are blocked. */
const SCRIPT = `
document.currentScript.remove();
delete window.RTCPeerConnection;
delete window.webkitRTCPeerConnection;
{
  const blocked = () => parent.postMessage('${DRAFT_BLOCKED}', '*');
  addEventListener('securitypolicyviolation', blocked);
  for (const type of ['dragover', 'drop']) addEventListener(type, (e) => e.dataTransfer?.types.includes('Files') && e.preventDefault());
  addEventListener('click', (e) => {
    const href = e.target.closest?.('a[href]')?.getAttribute('href').trim();
    if (href === undefined || e.defaultPrevented || /^javascript:/i.test(href)) return;
    e.preventDefault();
    if (href.startsWith('#')) location.hash = href;
    else blocked();
  });
}`;

/** The document to show for a draft. The policy comes first, so it holds before anything of the draft is
 *  parsed; the parser then takes the draft's own doctype, `<html>` and `<head>` as if nothing preceded
 *  them (a `srcdoc` is in standards mode without a doctype). */
export const draftDocument = (html: string) => `<meta http-equiv="Content-Security-Policy" content="${POLICY}"><script>${SCRIPT}</script>${html}`;
