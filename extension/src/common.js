// Shared by the background worker, popup and options page (classic script).
// Exposes one global: TORUST.
(function (g) {
  "use strict";

  const api = g.browser ?? g.chrome;
  const IS_FIREFOX = typeof g.browser !== "undefined" && !!g.browser.runtime?.getBrowserInfo;

  const HOST = "dev.mhdibrahimcn.torust";
  const MAX_URL = 8192;
  const MB = 1024 * 1024;

  const DEFAULT_EXTENSIONS = [
    // archives
    "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "lz", "lzma", "cab", "arj",
    // disk images
    "iso", "img", "dmg", "vhd", "vhdx", "vmdk", "qcow2", "ova",
    // installers and packages
    "exe", "msi", "msix", "msixbundle", "appx", "appimage", "deb", "rpm", "pkg", "apk", "xapk", "aab", "snap", "flatpak", "jar",
    // video
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "3gp", "ts",
    // audio
    "mp3", "flac", "wav", "aac", "m4a", "ogg", "oga", "opus", "wma", "aiff",
    // documents
    "pdf", "epub", "mobi", "djvu",
    // torrents
    "torrent",
  ];

  // MIME types that count as "matching" even when the name has no known extension.
  const MIME_PREFIXES = ["video/", "audio/"];
  const MIME_EXACT = new Set([
    "application/zip", "application/x-zip-compressed", "application/x-7z-compressed",
    "application/x-rar-compressed", "application/vnd.rar", "application/x-tar", "application/gzip",
    "application/x-gzip", "application/x-bzip2", "application/x-xz", "application/zstd",
    "application/x-iso9660-image", "application/x-apple-diskimage", "application/x-msdownload",
    "application/x-msi", "application/x-ms-installer", "application/vnd.debian.binary-package",
    "application/x-rpm", "application/x-redhat-package-manager", "application/vnd.android.package-archive",
    "application/java-archive", "application/pdf", "application/epub+zip", "application/x-bittorrent",
  ]);

  const DEFAULTS = Object.freeze({
    enabled: true,
    minSizeMB: 1,
    extensions: DEFAULT_EXTENSIONS.join(" "),
    useMime: true,
    blocklist: "",
    magnets: true,
    altBypass: true,
  });

  async function getSettings() {
    const { settings } = await api.storage.local.get("settings");
    return { ...DEFAULTS, ...(settings || {}) };
  }

  async function setSettings(patch) {
    const next = { ...(await getSettings()), ...patch };
    await api.storage.local.set({ settings: next });
    return next;
  }

  function parseList(text) {
    return String(text || "")
      .toLowerCase()
      .split(/[\s,;]+/)
      .map((s) => s.trim().replace(/^\*?\./, "")) // ".zip" / "*.example.com"
      .filter(Boolean);
  }

  function basename(path) {
    if (!path) return "";
    const s = String(path).split(/[\\/]/).pop() || "";
    return s.split(/[?#]/)[0];
  }

  function nameFromUrl(url) {
    try {
      const u = new URL(url);
      return decodeURIComponent(basename(u.pathname));
    } catch {
      return "";
    }
  }

  function extOf(name) {
    const n = String(name || "").toLowerCase();
    // tar.gz, tar.xz and friends still end in a listed extension.
    const m = n.match(/\.([a-z0-9]{1,12})$/);
    return m ? m[1] : "";
  }

  function hostOf(url) {
    try {
      return new URL(url).hostname.toLowerCase();
    } catch {
      return "";
    }
  }

  // Approximate registrable domain ("dl.example.co.uk" -> "example.co.uk").
  // Errs towards "different site", which only means fewer cookies are sent.
  function siteOf(host) {
    host = String(host || "").toLowerCase().replace(/\.$/, "");
    if (!host || /^[\d.]+$/.test(host) || host.includes(":")) return host;
    const l = host.split(".");
    if (l.length <= 2) return host;
    const sld = l[l.length - 2];
    const take = l[l.length - 1].length === 2 && (sld.length <= 3 || ["com", "net", "org", "gov", "edu", "ac", "co"].includes(sld)) ? 3 : 2;
    return l.slice(-take).join(".");
  }

  function sameSite(a, b) {
    const ha = hostOf(a);
    const hb = hostOf(b);
    return !!ha && !!hb && (ha === hb || siteOf(ha) === siteOf(hb));
  }

  // A fresh id per request, so a timed-out request can be withdrawn.
  function requestId() {
    const b = new Uint8Array(9);
    crypto.getRandomValues(b);
    return "x" + Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
  }

  function hostBlocked(host, list) {
    if (!host) return false;
    return list.some((e) => host === e || host.endsWith("." + e));
  }

  // URLs torust can fetch on its own. Everything else stays in the browser.
  function isFetchable(url) {
    if (typeof url !== "string" || url.length > MAX_URL) return false;
    return /^https?:\/\//i.test(url);
  }

  function isMagnet(url) {
    return typeof url === "string" && url.length <= MAX_URL && /^magnet:\?/i.test(url);
  }

  // Decide whether a browser download should go to torust.
  // info: {url, filename, mime, size, referrer}
  function matchesRules(settings, info) {
    if (!settings.enabled) return { ok: false, why: "capture off" };
    if (!isFetchable(info.url)) return { ok: false, why: "not http(s)" };
    const block = parseList(settings.blocklist);
    if (hostBlocked(hostOf(info.url), block) || hostBlocked(hostOf(info.referrer), block)) {
      return { ok: false, why: "site blocked" };
    }
    const size = Number(info.size);
    const min = Math.max(0, Number(settings.minSizeMB) || 0) * MB;
    if (size > 0 && size < min) return { ok: false, why: "too small" };

    const exts = new Set(parseList(settings.extensions));
    const name = info.filename || nameFromUrl(info.url);
    const ext = extOf(name) || extOf(nameFromUrl(info.url));
    if (ext && exts.has(ext)) return { ok: true };
    const mime = String(info.mime || "").toLowerCase().split(";")[0].trim();
    if (settings.useMime && mime) {
      if (MIME_EXACT.has(mime) || MIME_PREFIXES.some((p) => mime.startsWith(p))) {
        // Respect the list: a mime match only counts if the user kept that family.
        if (mime === "application/x-bittorrent" && !exts.has("torrent")) return { ok: false, why: "type" };
        return { ok: true };
      }
    }
    return { ok: false, why: "type not in list" };
  }

  function sendNative(msg, timeoutMs = 8000) {
    return new Promise((resolve) => {
      let settled = false;
      const finish = (r) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(r);
      };
      const timer = setTimeout(() => finish({ ok: false, error: "torust did not answer in time", timeout: true }), timeoutMs);
      try {
        Promise.resolve(api.runtime.sendNativeMessage(HOST, msg)).then(
          (r) => finish(r && typeof r === "object" ? r : { ok: false, error: "bad reply from torust" }),
          (e) => finish(nativeError(e)),
        );
      } catch (e) {
        finish(nativeError(e));
      }
    });
  }

  function nativeError(e) {
    const text = String((e && e.message) || e || "unknown error");
    const missing = /not found|no such native application|host not found|forbidden|access to the specified native messaging host/i.test(text);
    return { ok: false, error: text, missing };
  }

  function prettySize(n) {
    n = Number(n);
    if (!(n > 0)) return "";
    const u = ["B", "KB", "MB", "GB", "TB"];
    let i = 0;
    while (n >= 1024 && i < u.length - 1) {
      n /= 1024;
      i++;
    }
    return (i ? n.toFixed(n < 10 ? 1 : 0) : n) + " " + u[i];
  }

  g.TORUST = {
    api, IS_FIREFOX, HOST, MAX_URL, MB, DEFAULTS, DEFAULT_EXTENSIONS,
    getSettings, setSettings, parseList, basename, nameFromUrl, hostOf, siteOf, sameSite, requestId,
    isFetchable, isMagnet, matchesRules, sendNative, prettySize,
  };
})(globalThis);
