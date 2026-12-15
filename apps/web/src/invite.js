// A guest's invite (guest.html). Everything after # in the page's address
// is the invite, as Pace Remote wrote it: the browser never sends it to a
// server. This hands it to the app, as paceremote://guest/<the same text>,
// or to this browser's own visit (watch.js), which connects to the
// computer the invite names. Neither sends it anywhere else.

// Read once, then taken out of the address bar, so that it stays out of
// the browser's history, a shared screen and a bookmark. This tab keeps it
// (sessionStorage) so that a reload, and Join Again after one, still find
// it; closing the tab forgets it.
const KEPT = 'pace-remote-invite';
const payload = (() => {
  const fresh = location.hash.slice(1);
  if (fresh) {
    try { sessionStorage.setItem(KEPT, fresh); } catch { /* kept in memory only */ }
    history.replaceState(null, '', location.pathname + location.search);
    return fresh;
  }
  try { return sessionStorage.getItem(KEPT) || ''; } catch { return ''; }
})();
const link = `${location.origin}${location.pathname}#${payload}`;
const $ = (id) => document.getElementById(id);

/** What this browser lacks to show a computer itself, or nothing. */
function lacks() {
  if (!isSecureContext) return 'a secure page';
  if (typeof WebTransport !== 'function') return 'WebTransport';
  if (typeof VideoDecoder !== 'function' || typeof OffscreenCanvas !== 'function') return 'video decoding';
  return '';
}

function begin() {
  // The invite's own shape (docs/protocol.md, section 10.10): its number
  // and secret, where to try, and until when. A link cut short in a
  // message says so here, before anything is asked.
  const whole = /^[0-9A-Za-z]{7}-[0-9A-Za-z]{16}\?/.test(payload)
    && /[?&]at=[^&]+/.test(payload) && /[?&]end=\d+/.test(payload);
  if (!whole) {
    $('broken').hidden = false;
    return;
  }
  const parts = new URLSearchParams(payload.slice(payload.indexOf('?') + 1));

  // The computer's name, as its owner shows it: shown as plain text.
  // Cut between characters, not inside one (watch.js cleans it as the apps
  // do, once their Rust is loaded).
  const name = Array.from((parts.get('name') || '')
    .replace(/[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u202a-\u202e\u2066-\u2069]/g, '').trim()).slice(0, 40).join('');
  if (name) {
    $('invite-title').textContent = `You're invited to watch ${name}`;
    document.title = `Watch ${name} · Pace Remote`;
  }

  const ua = navigator.userAgent;
  const apple = /iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1);
  const android = /Android/i.test(ua);
  const platform = apple ? 'apple'
    : android ? 'android'
    : /Windows/.test(ua) ? 'windows'
    : /Macintosh|Mac OS X/.test(ua) ? 'mac'
    : /Linux|X11|CrOS/.test(ua) ? 'linux'
    : '';

  // The app, opened with the same invite. Android is asked by an intent,
  // which comes back to this page (`?app=none`) when the app isn't there.
  const app = `paceremote://guest/${payload}`;
  const back = `${location.origin}${location.pathname}?app=none#${payload}`;
  const open = android
    ? `intent://guest/${payload}#Intent;scheme=paceremote;package=com.paceremote.app;`
      + `S.browser_fallback_url=${encodeURIComponent(back)};end`
    : app;
  const missing = new URLSearchParams(location.search).get('app') === 'none';
  $('open').href = open;

  // This browser, when it can and the computer takes one.
  const lacking = lacks();
  const here = !lacking && parts.has('web');
  $('watch').hidden = !here;
  $('missing').hidden = !missing || here;
  if (!here) {
    $('open').className = 'btn btn-primary';
    if (lacking || !parts.has('web')) {
      $('why-not').textContent = lacking
        ? 'This browser can\'t show the computer itself. Use Pace Remote, or open this link in a current Chrome, Edge or Firefox.'
        : 'This computer takes guests in Pace Remote, not in a browser.';
      $('why-not').hidden = missing && !lacking;
    }
  } else {
    $('watch').addEventListener('click', async () => {
      $('watch').disabled = true;
      try {
        const { watch } = await import('./watch.js');
        await watch({ link: `paceremote://guest/${payload}`, places: places(parts) });
      } finally {
        $('watch').disabled = false;
      }
    });
    // Fetched while the invite is read, so that Join is quick.
    import('./watch.js').then(({ prepare }) => prepare(), () => {});
  }
  $('invite').hidden = false;

  $('copy').addEventListener('click', async (event) => {
    const button = event.currentTarget;
    const label = button.textContent;
    try {
      await navigator.clipboard.writeText(link);
      button.style.minWidth = `${button.offsetWidth}px`;
      button.textContent = 'Copied';
      setTimeout(() => { button.textContent = label; }, 2000);
    } catch {
      button.textContent = 'Copy this page\'s address';
    }
  });

  // Where to get the app: this device's first, the others a press away.
  const cells = document.querySelectorAll('[data-get]');
  if (platform) {
    for (const cell of cells) {
      const mine = cell.dataset.get === platform;
      cell.hidden = !mine;
      cell.classList.toggle('only', mine);
    }
    $('get-others').hidden = false;
    $('get-all').addEventListener('click', () => {
      for (const cell of cells) {
        cell.hidden = false;
        cell.classList.remove('only');
      }
      $('get-others').hidden = true;
    });
  }

  // Android opens the app at once when it's there: the intent asks, and a
  // phone without it comes back here, told so.
  if (android && !missing) location.replace(open);
}

/** The addresses an invite names, without their ports. */
function places(parts) {
  return (parts.get('at') || '').split(',').map((at) => at.replace(/:\d+$/, '').replace(/^\[|\]$/g, ''));
}

// The address's invite may change under an open page: a second invite
// opened in the same tab.
addEventListener('hashchange', () => location.reload());
begin();
