// Anvil: reloads this page when Anvil starts its app again (Rebuild on save, a Restart).
// At once, then every second the page is visible, it asks /__anvil/started on its own
// origin, which says when the app last started; a different answer reloads. The first ask
// is made in a background tab too, so a restart before the tab is shown still reloads it.
// A 404 there means the switch is off: it stops asking. Nothing is sent anywhere else.
// The page's fetch as it was when this ran, before the browser bridge's (`a.js`, after this
// one) wraps it: a restart's failed asks aren't the page's errors. A failure here is swallowed.
(() => {
  if (window.__anvilReload || typeof fetch !== "function") return;
  Object.defineProperty(window, "__anvilReload", { value: 1 });
  const get = fetch.bind(window);
  let first = null;
  const ask = async () => {
    if (document.hidden && first !== null) return;
    try {
      const r = await get("/__anvil/started", { cache: "no-store" });
      if (r.status === 404) return clearInterval(every);
      if (!r.ok) return;
      const t = await r.text();
      if (first === null) first = t;
      else if (t !== first) location.reload();
    } catch {}
  };
  const every = setInterval(ask, 1000);
  ask();
})();
