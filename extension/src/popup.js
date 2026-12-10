"use strict";
(async () => {
  const T = globalThis.TORUST;
  const api = T.api;
  const $ = (id) => document.getElementById(id);
  const ALL_URLS = { origins: ["<all_urls>"] };

  if (/Mac/i.test(navigator.platform || navigator.userAgent)) $("altkey").textContent = "Option";

  // settings
  const s = await T.getSettings();
  $("enabled").checked = !!s.enabled;
  $("minsize").value = String(s.minSizeMB);
  $("enabled").addEventListener("change", () => T.setSettings({ enabled: $("enabled").checked }));
  $("minsize").addEventListener("change", () => {
    const v = Math.max(0, Math.round(Number($("minsize").value) || 0));
    $("minsize").value = String(v);
    T.setSettings({ minSizeMB: v });
  });

  // site access (cookies)
  const showAccess = async () => {
    const has = await api.permissions.contains(ALL_URLS).catch(() => false);
    $("access").hidden = has;
  };
  $("grant").addEventListener("click", () => {
    // Must be called straight from the click for the browser to show the prompt.
    api.permissions.request(ALL_URLS).then(showAccess, showAccess);
  });
  showAccess();

  // buttons
  $("rules").addEventListener("click", () => {
    api.runtime.openOptionsPage();
    window.close();
  });
  $("open").addEventListener("click", async () => {
    $("open").disabled = true;
    const r = await api.runtime.sendMessage({ t: "open" }).catch((e) => ({ ok: false, error: String(e) }));
    $("open").disabled = false;
    const msg = $("open-msg");
    if (r && r.ok) {
      window.close();
      return;
    }
    msg.hidden = false;
    msg.textContent = r && r.missing
      ? "torust isn't installed for this browser yet."
      : "Couldn't open torust: " + ((r && r.error) || "no answer");
  });

  // status
  const setStatus = (cls, text, title) => {
    $("status-dot").className = "dot " + cls;
    $("status-text").textContent = text;
    $("status").title = title || "";
  };
  api.runtime.sendMessage({ t: "ping" }).then((r) => {
    if (r && r.ok) {
      setStatus(r.app_running ? "good" : "warn", r.app_running ? "Connected" : "App closed", r.app_running
        ? "torust " + (r.version || "") + " is running"
        : "torust will start when a download is sent");
    } else {
      setStatus("bad", "Not connected", (r && r.error) || "");
      $("missing").hidden = false;
    }
  }, (e) => {
    setStatus("bad", "Not connected", String(e));
    $("missing").hidden = false;
  });

  // recent
  const { recent = [] } = await api.storage.local.get("recent");
  if (recent.length) {
    const ol = $("recent");
    ol.textContent = "";
    for (const it of recent.slice(0, 5)) {
      const li = document.createElement("li");
      const dot = document.createElement("span");
      dot.className = "dot " + (it.ok ? "good" : "bad");
      const name = document.createElement("span");
      name.className = "name";
      name.textContent = it.name || it.url;
      name.title = it.ok ? it.url : (it.error || "failed") + "\n" + it.url;
      const when = document.createElement("span");
      when.className = "when";
      when.textContent = ago(it.ts);
      li.append(dot, name, when);
      ol.append(li);
    }
  }

  function ago(ts) {
    const sec = Math.max(0, Math.round((Date.now() - ts) / 1000));
    if (sec < 60) return "now";
    if (sec < 3600) return Math.round(sec / 60) + "m";
    if (sec < 86400) return Math.round(sec / 3600) + "h";
    return Math.round(sec / 86400) + "d";
  }
})();
