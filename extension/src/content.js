// Registered for every page once the user grants site access (background.js):
// Alt/Option-click bypass, magnet: links, selection links.
(() => {
  "use strict";
  const api = globalThis.browser ?? globalThis.chrome;
  if (!api || !api.runtime || !api.runtime.id) return;

  let cfg = { enabled: true, magnets: true, altBypass: true };
  const apply = (s) => {
    if (s) cfg = { ...cfg, ...s };
  };
  api.storage.local.get("settings").then((r) => apply(r && r.settings), () => {});
  api.storage.onChanged.addListener((c, area) => {
    if (area === "local" && c.settings) apply(c.settings.newValue);
  });

  const tell = (msg) => {
    try {
      return Promise.resolve(api.runtime.sendMessage(msg));
    } catch {
      return Promise.reject(new Error("extension unavailable"));
    }
  };

  const linkOf = (e) => {
    const path = typeof e.composedPath === "function" ? e.composedPath() : [e.target];
    for (const n of path) {
      if (n && n.nodeType === 1 && n.localName === "a" && n.href) {
        return typeof n.href === "string" ? n.href : n.href.baseVal || "";
      }
    }
    return "";
  };

  // Download events don't say which keys were held, so report Alt/Option clicks first.
  const onPointer = (e) => {
    // Only real user input: a page can dispatch synthetic events.
    if (!e.isTrusted || !cfg.altBypass || !e.altKey || e.button !== 0) return;
    tell({ t: "bypass", url: linkOf(e) || null }).catch(() => {});
  };
  document.addEventListener("mousedown", onPointer, true);

  document.addEventListener(
    "click",
    (e) => {
      if (!e.isTrusted || e.button !== 0 || e.defaultPrevented) return;
      if (!cfg.enabled || !cfg.magnets) return;
      if (e.altKey && cfg.altBypass) return; // let the OS handler take it
      const href = linkOf(e);
      if (!/^magnet:\?/i.test(href) || href.length > 8192) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      const fallback = () => {
        // torust is not reachable: behave like a normal magnet click (OS handler).
        // Navigating doesn't fire click, so this can't loop.
        window.location.href = href;
      };
      tell({ t: "magnet", url: href }).then((r) => {
        if (!r || !r.ok) fallback();
      }, fallback);
    },
    true,
  );

  api.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
    if (!msg || msg.t !== "selectionLinks") return false;
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || !sel.rangeCount) return false;
    const out = [];
    for (const a of document.querySelectorAll("a[href]")) {
      if (sel.containsNode(a, true) && typeof a.href === "string") out.push(a.href);
      if (out.length >= 500) break;
    }
    sendResponse(out);
    return false;
  });
})();
