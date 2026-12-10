"use strict";
(async () => {
  const T = globalThis.TORUST;
  const api = T.api;
  const $ = (id) => document.getElementById(id);
  const ALL_URLS = { origins: ["<all_urls>"] };

  if (/Mac/i.test(navigator.platform || navigator.userAgent)) $("altkey").textContent = "Option";

  const fill = (s) => {
    $("enabled").checked = !!s.enabled;
    $("minsize").value = String(s.minSizeMB);
    $("extensions").value = s.extensions;
    $("usemime").checked = !!s.useMime;
    $("blocklist").value = T.parseList(s.blocklist).join("\n");
    $("magnets").checked = !!s.magnets;
    $("altbypass").checked = !!s.altBypass;
  };
  fill(await T.getSettings());

  let savedTimer = 0;
  const save = async (patch) => {
    await T.setSettings(patch);
    $("saved").textContent = "Saved.";
    clearTimeout(savedTimer);
    savedTimer = setTimeout(() => ($("saved").textContent = "Changes save automatically."), 1500);
  };

  $("enabled").addEventListener("change", (e) => save({ enabled: e.target.checked }));
  $("usemime").addEventListener("change", (e) => save({ useMime: e.target.checked }));
  $("magnets").addEventListener("change", (e) => save({ magnets: e.target.checked }));
  $("altbypass").addEventListener("change", (e) => save({ altBypass: e.target.checked }));
  $("minsize").addEventListener("change", (e) => {
    const v = Math.max(0, Math.round(Number(e.target.value) || 0));
    e.target.value = String(v);
    save({ minSizeMB: v });
  });
  $("extensions").addEventListener("change", (e) => {
    const list = T.parseList(e.target.value);
    e.target.value = list.join(" ");
    save({ extensions: list.join(" ") });
  });
  $("blocklist").addEventListener("change", (e) => {
    const list = T.parseList(e.target.value);
    e.target.value = list.join("\n");
    save({ blocklist: list.join("\n") });
  });
  $("reset").addEventListener("click", async () => {
    await api.storage.local.set({ settings: { ...T.DEFAULTS } });
    fill(T.DEFAULTS);
    $("saved").textContent = "Defaults restored.";
  });

  const showAccess = async () => {
    const has = await api.permissions.contains(ALL_URLS).catch(() => false);
    $("grant").textContent = has ? "Remove" : "Allow";
    $("grant").classList.toggle("primary", !has);
  };
  $("grant").addEventListener("click", () => {
    const p = $("grant").textContent === "Remove" ? api.permissions.remove(ALL_URLS) : api.permissions.request(ALL_URLS);
    p.then(showAccess, showAccess);
  });
  showAccess();
})();
