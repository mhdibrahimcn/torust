// torust browser capture. Chromium: MV3 service worker. Firefox: MV3 event page.
"use strict";

if (typeof importScripts === "function" && typeof TORUST === "undefined") {
  importScripts("common.js");
}

const T = globalThis.TORUST;
const api = T.api;
const SELF_ID = api.runtime.id;
const SOURCE = T.IS_FIREFOX ? "firefox" : "chrome";
const ALL_URLS = { origins: ["<all_urls>"] };
const HAS_DETERMINING = !!api.downloads.onDeterminingFilename;

// ---------------------------------------------------------------- state

let settings = { ...T.DEFAULTS };
let hasHostAccess = false;
let askedAccess = true; // until storage says otherwise
// The worker can be woken by the very event we must handle; wait on this.
const ready = (async () => {
  try {
    settings = await T.getSettings();
  } catch {}
  try {
    hasHostAccess = await api.permissions.contains(ALL_URLS);
  } catch {}
  try {
    askedAccess = !!(await api.storage.local.get("askedAccess")).askedAccess;
  } catch {}
  updateBadge();
})();

api.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && changes.settings) {
    settings = { ...T.DEFAULTS, ...(changes.settings.newValue || {}) };
    updateBadge();
  }
});
api.permissions.onAdded?.addListener(async () => {
  hasHostAccess = await api.permissions.contains(ALL_URLS).catch(() => false);
});
api.permissions.onRemoved?.addListener(async () => {
  hasHostAccess = await api.permissions.contains(ALL_URLS).catch(() => false);
});

// Alt/Option-click bypass, reported by the content script just before the click.
const bypass = { until: 0, urls: new Map() };
// URLs we hand back to the browser ourselves; never capture those again.
const retriggered = new Map();

function remember(map, key, ms) {
  const now = Date.now();
  for (const [k, exp] of map) if (exp < now) map.delete(k);
  map.set(key, now + ms);
}
function take(map, key) {
  const exp = map.get(key);
  if (exp === undefined) return false;
  map.delete(key);
  return exp >= Date.now();
}
function bypassed(url) {
  if (take(bypass.urls, url)) return true;
  if (Date.now() < bypass.until) {
    bypass.until = 0;
    return true;
  }
  return false;
}

// ---------------------------------------------------------------- helpers

function storeIdFor(item) {
  if (item.cookieStoreId) return item.cookieStoreId; // Firefox (containers, private)
  if (T.IS_FIREFOX) return undefined;
  return item.incognito ? "1" : "0"; // Chromium
}

async function cookiesFor(url, storeId) {
  if (!hasHostAccess || !api.cookies || !T.isFetchable(url)) return undefined;
  try {
    const q = { url };
    if (storeId) q.storeId = storeId;
    if (T.IS_FIREFOX) q.firstPartyDomain = null; // needed when first-party isolation is on
    const list = await api.cookies.getAll(q);
    if (!list || !list.length) return undefined;
    return list.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return undefined;
  }
}

async function buildRequest({ url, filename, referrer, size, mime, storeId }) {
  const req = { v: 1, type: "download", url, source: SOURCE };
  const name = T.basename(filename);
  if (name) req.filename = name;
  if (referrer && /^https?:/i.test(referrer)) req.referrer = referrer;
  req.user_agent = navigator.userAgent;
  const cookies = await cookiesFor(url, storeId);
  if (cookies) req.cookies = cookies;
  if (Number(size) > 0) req.size = Math.floor(Number(size));
  if (mime) req.mime = String(mime);
  return req;
}

async function record(entry) {
  try {
    const { recent = [] } = await api.storage.local.get("recent");
    recent.unshift({ ...entry, ts: Date.now() });
    await api.storage.local.set({ recent: recent.slice(0, 5) });
  } catch {}
}

let badgeTimer = 0;
function flash(text, color) {
  clearTimeout(badgeTimer);
  api.action.setBadgeBackgroundColor({ color }).catch?.(() => {});
  api.action.setBadgeText({ text }).catch?.(() => {});
  badgeTimer = setTimeout(updateBadge, 4000);
}
function updateBadge() {
  const off = !settings.enabled;
  api.action.setBadgeBackgroundColor({ color: "#6e625b" }).catch?.(() => {});
  api.action.setBadgeText({ text: off ? "off" : "" }).catch?.(() => {});
}

async function send(req, label) {
  const resp = await T.sendNative(req);
  await record({
    url: req.url,
    name: req.filename || T.nameFromUrl(req.url) || req.url,
    ok: !!resp.ok,
    error: resp.ok ? undefined : resp.error,
    label,
  });
  flash(resp.ok ? "↓" : "!", resp.ok ? "#f74c00" : "#e0475b");
  return resp;
}

// ---------------------------------------------------------------- download capture

function skipItem(item) {
  if (item.byExtensionId && item.byExtensionId === SELF_ID) return true;
  if (take(retriggered, item.url) || (item.finalUrl && take(retriggered, item.finalUrl))) return true;
  if (item.state && item.state !== "in_progress") return true;
  if (settings.altBypass && (bypassed(item.url) || (item.finalUrl && bypassed(item.finalUrl)))) return true;
  return false;
}

function itemInfo(item) {
  const url = item.finalUrl && T.isFetchable(item.finalUrl) ? item.finalUrl : item.url;
  return {
    url,
    filename: T.basename(item.filename),
    mime: item.mime,
    size: item.totalBytes > 0 ? item.totalBytes : item.fileSize > 0 ? item.fileSize : undefined,
    referrer: item.referrer,
    storeId: storeIdFor(item),
  };
}

async function eraseItem(id) {
  try {
    await api.downloads.cancel(id);
  } catch {}
  try {
    await api.downloads.erase({ id });
  } catch {}
}

// Give a download back to the browser after we already stopped it.
async function retrigger(info) {
  remember(retriggered, info.url, 30000);
  try {
    await api.downloads.download({ url: info.url, conflictAction: "uniquify" });
  } catch {}
}

// Chromium: hold the download in onDeterminingFilename (before Save As), ask torust,
// cancel only after torust says ok. Every path calls suggest() at most once.
if (HAS_DETERMINING) {
  api.downloads.onDeterminingFilename.addListener((item, suggest) => {
    let called = false;
    const release = () => {
      if (called) return;
      called = true;
      try {
        suggest();
      } catch {}
    };
    (async () => {
      await ready;
      if (skipItem(item)) return release();
      const info = itemInfo(item);
      if (!T.matchesRules(settings, info).ok) return release();
      const resp = await send(await buildRequest(info), "captured");
      if (!resp.ok) return release(); // host missing / refused: browser keeps it
      called = true; // the download is being removed; no filename to suggest
      try {
        await api.downloads.cancel(item.id);
      } catch {
        // Could not cancel: let it finish in the browser rather than leave it stuck.
        called = false;
        return release();
      }
      try {
        await api.downloads.erase({ id: item.id });
      } catch {}
    })().catch(release);
    return true;
  });
}

// Firefox (no onDeterminingFilename): pause on creation, hand off, cancel on ok,
// resume (or re-download) otherwise.
api.downloads.onCreated.addListener((item) => {
  if (HAS_DETERMINING) return;
  (async () => {
    await ready;
    if (skipItem(item)) return;
    const info = itemInfo(item);
    if (!T.matchesRules(settings, info).ok) return;
    let paused = false;
    try {
      await api.downloads.pause(item.id);
      paused = true;
    } catch {}
    const resp = await send(await buildRequest(info), "captured");
    if (resp.ok) {
      await eraseItem(item.id);
      return;
    }
    if (!paused) return; // it never stopped
    try {
      await api.downloads.resume(item.id);
    } catch {
      const [cur] = await api.downloads.search({ id: item.id }).catch(() => []);
      if (!cur || cur.state !== "in_progress") {
        await eraseItem(item.id);
        await retrigger(info);
      }
    }
  })().catch(() => {});
});

// ---------------------------------------------------------------- context menus

function setupMenus() {
  Promise.resolve(api.contextMenus.removeAll()).catch(() => {}).then(() => {
    api.contextMenus.create({ id: "torust-link", title: "Download with torust", contexts: ["link"] });
    api.contextMenus.create({ id: "torust-media", title: "Download with torust", contexts: ["image", "video", "audio"] });
    api.contextMenus.create({ id: "torust-selection", title: "Download all links with torust", contexts: ["selection"] });
  });
}
api.runtime.onInstalled.addListener(setupMenus);
api.runtime.onStartup?.addListener(setupMenus);

function tabStore(tab) {
  if (!tab) return undefined;
  if (tab.cookieStoreId) return tab.cookieStoreId;
  if (T.IS_FIREFOX) return undefined;
  return tab.incognito ? "1" : "0";
}

async function sendUrl(url, ctx) {
  if (T.isMagnet(url)) {
    return send({ v: 1, type: "download", url, source: SOURCE }, "magnet");
  }
  if (!T.isFetchable(url)) {
    flash("!", "#e0475b");
    return { ok: false, error: "torust can only fetch http(s) and magnet links" };
  }
  const req = await buildRequest({ url, referrer: ctx.pageUrl, storeId: ctx.storeId });
  return send(req, ctx.label);
}

api.contextMenus.onClicked.addListener((info, tab) => {
  // A menu click is a user gesture: ask for site access once, synchronously, so that
  // cookies can be sent. Without it the download still goes out, just without cookies.
  if (!hasHostAccess && !askedAccess) {
    askedAccess = true;
    api.storage.local.set({ askedAccess: true }).catch(() => {});
    try {
      const p = api.permissions.request(ALL_URLS);
      if (p && p.then) p.then((g) => (hasHostAccess = !!g), () => {});
    } catch {}
  }
  const ctx = { pageUrl: info.pageUrl || info.frameUrl, storeId: tabStore(tab), label: "menu" };
  (async () => {
    await ready;
    if (info.menuItemId === "torust-link" && info.linkUrl) {
      await sendUrl(info.linkUrl, ctx);
    } else if (info.menuItemId === "torust-media" && info.srcUrl) {
      await sendUrl(info.srcUrl, ctx);
    } else if (info.menuItemId === "torust-selection" && tab && tab.id >= 0) {
      let links = [];
      try {
        links = await api.tabs.sendMessage(tab.id, { t: "selectionLinks" }, { frameId: info.frameId || 0 });
      } catch {}
      if (!Array.isArray(links)) links = [];
      const seen = new Set();
      for (const u of links.slice(0, 500)) {
        if (typeof u !== "string" || seen.has(u)) continue;
        seen.add(u);
        if (!T.isFetchable(u) && !T.isMagnet(u)) continue;
        await sendUrl(u, { ...ctx, label: "selection" });
      }
    }
  })().catch(() => {});
});

// ---------------------------------------------------------------- messages

async function onMessage(msg, sender) {
  if (!msg || typeof msg !== "object") return undefined;
  // Content scripts may only report clicks; the popup/options pages can do more.
  const fromPage = sender && sender.tab;
  switch (msg.t) {
    case "bypass":
      await ready;
      if (!settings.altBypass) return { ok: true };
      bypass.until = Date.now() + 2500;
      if (typeof msg.url === "string") remember(bypass.urls, msg.url, 10000);
      return { ok: true };
    case "magnet": {
      await ready;
      if (!settings.enabled || !settings.magnets || !T.isMagnet(msg.url)) return { ok: false, error: "off" };
      return send({ v: 1, type: "download", url: msg.url, source: SOURCE }, "magnet");
    }
    case "ping":
      if (fromPage) return undefined;
      return T.sendNative({ v: 1, type: "ping" }, 4000);
    case "open":
      if (fromPage) return undefined;
      // Not part of the v1 contract; older hosts answer ok:false, which the popup shows.
      return T.sendNative({ v: 1, type: "open" }, 6000);
    default:
      return undefined;
  }
}

api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  onMessage(msg, sender).then(
    (r) => sendResponse(r),
    (e) => sendResponse({ ok: false, error: String(e) }),
  );
  return true;
});
