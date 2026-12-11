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
  await syncContentScript();
  updateBadge();
})();

// The content script (magnet clicks, Alt-click bypass, selection links) runs
// only after the user grants site access: no static <all_urls> injection and
// no install-time "read and change all your data" warning.
const CONTENT_ID = "torust-content";
async function syncContentScript() {
  if (!api.scripting?.registerContentScripts) return;
  try {
    const have = await api.scripting.getRegisteredContentScripts({ ids: [CONTENT_ID] });
    if (hasHostAccess && !have.length) {
      await api.scripting.registerContentScripts([
        { id: CONTENT_ID, matches: ["<all_urls>"], js: ["content.js"], runAt: "document_start", allFrames: true },
      ]);
    } else if (!hasHostAccess && have.length) {
      await api.scripting.unregisterContentScripts({ ids: [CONTENT_ID] });
    }
  } catch {}
}

api.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && changes.settings) {
    settings = { ...T.DEFAULTS, ...(changes.settings.newValue || {}) };
    updateBadge();
  }
});
api.permissions.onAdded?.addListener(async () => {
  hasHostAccess = await api.permissions.contains(ALL_URLS).catch(() => false);
  await syncContentScript();
});
api.permissions.onRemoved?.addListener(async () => {
  hasHostAccess = await api.permissions.contains(ALL_URLS).catch(() => false);
  await syncContentScript();
});

// Alt/Option-click bypass, reported by the content script just before the click:
// the clicked link's URL, or (no link) downloads whose referrer is that page.
// Never a blanket "skip the next download in any tab".
const bypass = { urls: new Map(), pages: new Map() };
// Magnet messages per tab, to stop a page from flooding the host.
const magnetLog = new Map();
const MAGNETS_PER_WINDOW = 3;
const MAGNET_WINDOW_MS = 10000;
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
function bypassed(url, referrer) {
  if (take(bypass.urls, url)) return true;
  return !!referrer && take(bypass.pages, referrer);
}

function magnetAllowed(tabId) {
  const now = Date.now();
  const recent = (magnetLog.get(tabId) || []).filter((t) => now - t < MAGNET_WINDOW_MS);
  if (recent.length >= MAGNETS_PER_WINDOW) {
    magnetLog.set(tabId, recent);
    return false;
  }
  recent.push(now);
  magnetLog.set(tabId, recent);
  return true;
}

// ---------------------------------------------------------------- helpers

function storeIdFor(item) {
  if (item.cookieStoreId) return item.cookieStoreId; // Firefox (containers, private)
  if (T.IS_FIREFOX) return undefined;
  return item.incognito ? "1" : "0"; // Chromium
}

// The cookies the browser itself would send with this download. cookies.getAll
// ignores SameSite, so SameSite=Strict cookies are dropped unless the download
// came from a page of the same site (a cross-site page must not get them
// replayed). Lax and None cookies go with top-level downloads in the browser too.
async function cookiesFor(url, storeId, initiator) {
  if (!hasHostAccess || !api.cookies || !T.isFetchable(url)) return undefined;
  try {
    const q = { url };
    if (storeId) q.storeId = storeId;
    if (T.IS_FIREFOX) q.firstPartyDomain = null; // needed when first-party isolation is on
    let list = await api.cookies.getAll(q);
    if (!list || !list.length) return undefined;
    const sameSite = !!initiator && T.sameSite(initiator, url);
    if (!sameSite) list = list.filter((c) => String(c.sameSite || "").toLowerCase() !== "strict");
    if (!list.length) return undefined;
    return list.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return undefined;
  }
}

async function buildRequest({ url, filename, referrer, size, mime, storeId, incognito }) {
  const req = { v: 1, type: "download", id: T.requestId(), url, source: SOURCE };
  // Private windows: torust keeps the cookies in memory only.
  if (incognito) req.private = true;
  const name = T.basename(filename);
  if (name) req.filename = name;
  if (referrer && /^https?:/i.test(referrer)) req.referrer = referrer;
  req.user_agent = navigator.userAgent;
  const cookies = await cookiesFor(url, storeId, referrer);
  if (cookies) req.cookies = cookies;
  if (Number(size) > 0) req.size = Math.floor(Number(size));
  if (mime) req.mime = String(mime);
  return req;
}

async function record(...entries) {
  try {
    const { recent = [] } = await api.storage.local.get("recent");
    for (const entry of entries) recent.unshift({ ...entry, ts: Date.now() });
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

// Send one request. On a timeout the host may still have queued it, so take it
// back: withdrawn means the browser keeps its download; not withdrawn means an
// app already has it, which counts as sent (no second copy).
async function deliver(req) {
  const resp = await T.sendNative(req);
  if (!resp.timeout || !req.id) return resp;
  const w = await T.sendNative({ v: 1, type: "withdraw", id: req.id });
  if (w && w.ok && w.withdrawn === false) return { ok: true, id: req.id, late: true };
  return resp;
}

function entryFor(req, resp, label) {
  return {
    url: req.url,
    name: req.filename || T.nameFromUrl(req.url) || req.url,
    ok: !!resp.ok,
    error: resp.ok ? undefined : resp.error,
    label,
  };
}

async function send(req, label) {
  const resp = await deliver(req);
  await record(entryFor(req, resp, label));
  flash(resp.ok ? "↓" : "!", resp.ok ? "#f74c00" : "#e0475b");
  return resp;
}

// Many requests per message: the browser starts one host process per
// message. Chunks stay well under the host's 1 MB message cap.
const BATCH_MAX = 100;
const BATCH_BYTES = 768 * 1024;
// Set once a host answers that it has no download_many (older torust).
let batchUnsupported = false;

// The native host caps a frame in UTF-8 bytes, so measure bytes, not UTF-16 units.
const utf8 = new TextEncoder();

function chunks(reqs) {
  const out = [];
  let cur = [];
  let bytes = 0;
  for (const r of reqs) {
    const n = utf8.encode(JSON.stringify(r)).length;
    if (cur.length && (cur.length >= BATCH_MAX || bytes + n > BATCH_BYTES)) {
      out.push(cur);
      cur = [];
      bytes = 0;
    }
    cur.push(r);
    bytes += n;
  }
  if (cur.length) out.push(cur);
  return out;
}

// One reply per request, in order; same meaning as deliver().
async function deliverMany(reqs) {
  const oneByOne = async () => {
    const out = [];
    for (const r of reqs) out.push(await deliver(r));
    return out;
  };
  if (batchUnsupported || reqs.length === 1) return oneByOne();
  const resp = await T.sendNative({ v: 1, type: "download_many", items: reqs }, 8000 + 50 * reqs.length);
  if (resp.ok && Array.isArray(resp.results) && resp.results.length === reqs.length) {
    return resp.results.map((r) => (r && typeof r === "object" ? r : { ok: false, error: "bad reply from torust" }));
  }
  if (!resp.ok && /unknown message type/.test(String(resp.error || ""))) {
    batchUnsupported = true;
    return oneByOne();
  }
  if (!resp.timeout) return reqs.map(() => resp);
  // Timed out: take back what no app has claimed, as deliver() does.
  const out = [];
  for (const r of reqs) {
    const w = await T.sendNative({ v: 1, type: "withdraw", id: r.id });
    out.push(w && w.ok && w.withdrawn === false ? { ok: true, id: r.id, late: true } : resp);
  }
  return out;
}

async function sendMany(reqs, label) {
  let allOk = true;
  for (const chunk of chunks(reqs)) {
    const replies = await deliverMany(chunk);
    await record(...chunk.map((r, i) => entryFor(r, replies[i], T.isMagnet(r.url) ? "magnet" : label)));
    if (replies.some((r) => !r.ok)) allOk = false;
  }
  if (reqs.length) flash(allOk ? "↓" : "!", allOk ? "#f74c00" : "#e0475b");
}

// ---------------------------------------------------------------- download capture

function skipItem(item) {
  if (item.byExtensionId && item.byExtensionId === SELF_ID) return true;
  if (take(retriggered, item.url) || (item.finalUrl && take(retriggered, item.finalUrl))) return true;
  if (item.state && item.state !== "in_progress") return true;
  if (settings.altBypass && (bypassed(item.url, item.referrer) || (item.finalUrl && bypassed(item.finalUrl)))) return true;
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
    incognito: !!item.incognito,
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

// The request for a link or magnet; undefined when torust can't fetch it.
async function requestFor(url, ctx) {
  if (T.isMagnet(url)) return { v: 1, type: "download", id: T.requestId(), url, source: SOURCE };
  if (!T.isFetchable(url)) return undefined;
  return buildRequest({ url, referrer: ctx.pageUrl, storeId: ctx.storeId, incognito: ctx.incognito });
}

async function sendUrl(url, ctx) {
  const req = await requestFor(url, ctx);
  if (!req) {
    flash("!", "#e0475b");
    return { ok: false, error: "torust can only fetch http(s) and magnet links" };
  }
  return send(req, T.isMagnet(url) ? "magnet" : ctx.label);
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
  const ctx = { pageUrl: info.pageUrl || info.frameUrl, storeId: tabStore(tab), incognito: !!tab?.incognito, label: "menu" };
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
      const reqs = [];
      for (const u of links.slice(0, 500)) {
        if (typeof u !== "string" || seen.has(u)) continue;
        seen.add(u);
        const req = await requestFor(u, ctx);
        if (req) reqs.push(req);
      }
      await sendMany(reqs, "selection");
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
      if (!settings.altBypass || !fromPage) return { ok: true };
      if (typeof msg.url === "string" && msg.url) remember(bypass.urls, msg.url, 10000);
      else if (typeof sender.url === "string") remember(bypass.pages, sender.url, 2500);
      return { ok: true };
    case "magnet": {
      await ready;
      if (!settings.enabled || !settings.magnets || !T.isMagnet(msg.url)) return { ok: false, error: "off" };
      if (fromPage && !magnetAllowed(sender.tab.id)) return { ok: false, error: "too many magnet links from this page" };
      return send({ v: 1, type: "download", id: T.requestId(), url: msg.url, source: SOURCE, private: !!sender?.tab?.incognito || undefined }, "magnet");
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
