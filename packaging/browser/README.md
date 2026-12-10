# torust browser extension

The extension sends browser downloads, magnet links and `.torrent` files to torust.
It talks to the native messaging host `dev.mhdibrahimcn.torust`, which is the torust
binary running as `torust native-host`.

- Source: `extension/src/`, shared by both builds.
- Chromium build (Chrome, Edge, Brave, Arc, Opera, Vivaldi): `extension/chrome/`, Manifest V3 service worker.
- Firefox build: `extension/firefox/`, Manifest V3 with an event page. It needs Firefox 128 or later.
- Fixed Chromium extension ID: `pifnkoklaalmjkpehgeiggnbnchbjhjm` (see `EXTENSION_ID`).
- Firefox add-on ID: `torust@mhdibrahimcn.dev`.

## Build

```sh
sh extension/build.sh            # copies src/ into chrome/ and firefox/, zips into extension/dist/
sh extension/build.sh chrome     # one target only
```

You only need POSIX `sh`, `cp` and `zip`. npm is not required.

## Install for development

1. Build the extension (see above).
2. Register the native host: `torust browser install` (add `--chrome`, `--firefox`, `--edge`,
   `--brave` or `--chromium` to choose browsers). Check it with `torust browser status`.
3. Load the extension:
   - **Chrome / Edge / Brave / Arc / Opera:** open `chrome://extensions` (or `edge://extensions`,
     and so on), turn on Developer mode, click **Load unpacked**, and pick `extension/chrome/`.
     The ID will be `pifnkoklaalmjkpehgeiggnbnchbjhjm` because the manifest has a fixed `key`.
     The native host only accepts that ID.
   - **Firefox:** open `about:debugging#/runtime/this-firefox`, click **Load Temporary Add-on**,
     and pick `extension/firefox/manifest.json`. The add-on is removed when Firefox restarts.
     To keep it installed, sign the zip on AMO, or use Developer Edition or Nightly with
     `xpinstall.signatures.required=false`.
4. Restart the browser after `torust browser install` so it picks up the host manifest.
5. Open the toolbar popup. "Connected" means the host answered a ping.

Store links: not published yet (Chrome Web Store, Edge Add-ons and AMO are TBD).

## What it captures

The extension captures a download when all of the following are true:

- Capture is turned on.
- The file's URL is `http(s)`. `blob:`, `data:`, `file:` and extension pages always stay
  in the browser.
- The file's extension is in the list. If MIME matching is on, the MIME type is checked too.
  The default list covers archives, disk images, installers, video, audio, PDF and e-books,
  and `.torrent`.
- The file is at least the minimum size (default 1 MB). The size is checked only when the
  browser knows it.
- Neither the file's site nor the page's site is on the blocklist.
- You were not holding Alt (Option on macOS) when you clicked the link.

Downloads that the extension itself starts again are never captured a second time.

How it captures depends on the browser:

- **Chromium:** it uses `downloads.onDeterminingFilename`. The browser holds the download
  (before the Save As dialog) while torust is asked. The browser's copy is cancelled and erased
  only after the host replies `{"ok":true}`. If the host is missing or replies `ok:false`, the
  browser keeps the download as usual. On a timeout (8 s) the extension sends
  `{"type":"withdraw","id":…}`: if the request was still waiting it is taken back and the
  browser keeps the download; if an app already claimed it, it counts as sent (no second copy).
- **Firefox:** there is no `onDeterminingFilename`, so it uses `downloads.onCreated`. The
  download is paused, then sent to torust. If the host replies ok, the download is cancelled
  and erased. Otherwise it is resumed. If it can't be resumed, it is started again with
  `downloads.download`, and that new download is skipped by capture.

The extension also does the following:

- **Magnet links:** a content script catches real (trusted) clicks on `magnet:` links, at most
  3 per tab per 10 s, and sends
  `{"type":"download","url":"magnet:?..."}`. If torust can't be reached, the link opens in the
  usual OS handler. **The native host must accept `magnet:` URLs as well as `http(s)`.** The
  core engine already handles magnets.
- **Context menu:** "Download with torust" appears on links, images, video and audio.
  "Download all links with torust" appears on a text selection. Up to 500 links are sent,
  one request each, with duplicates removed.

## Request fields

The extension follows the v1 contract:

```json
{"v":1,"type":"download","id":"x3f…","url":"https://…","filename":"a.zip","referrer":"https://page/",
 "user_agent":"Mozilla/5.0 …","cookies":"k=v; k2=v2","size":123,"mime":"application/zip",
 "source":"chrome","private":false}
{"v":1,"type":"withdraw","id":"x3f…"}
{"v":1,"type":"ping"}
```

- `id`: a random id per request, used by `withdraw` after a timeout.
- `private`: the download came from an incognito/private window; torust keeps its cookies in
  memory only.

- `referrer`: the browser's referrer for the download, or the page URL for context-menu items.
- `user_agent`: `navigator.userAgent`.
- `cookies`: only the cookies for that one URL, from `cookies.getAll({url, storeId})`. It uses
  the right store for incognito, private windows and Firefox containers. `SameSite=Strict`
  cookies are left out unless the download's referrer is the same site as the URL, as the
  browser itself would do for a cross-site download. This field is sent
  only after the user grants the optional `<all_urls>` host permission. The popup and options
  page explain why and have an **Allow** button. The first context-menu use also asks once.

**Contract extension:** the popup's "Open torust" button sends `{"v":1,"type":"open"}`. A host
that doesn't support it replies `ok:false`, and the popup shows that error. To support it,
start or focus the desktop app the same way the host does for a download.

## Permissions

- `downloads`: watch, hold, cancel and erase browser downloads.
- `nativeMessaging`: talk to `dev.mhdibrahimcn.torust`.
- `contextMenus`: the "Download with torust" menu items.
- `storage`: settings and the last 5 sent items.
- `cookies`: read cookies for the file being sent. This only works after host access is granted.
- `scripting`: register the content script once host access is granted.
- `optional_host_permissions: <all_urls>`: asked for at runtime, to read those cookies and to
  run the content script. Nothing needs it at install, so there is no install-time "read and
  change data on all sites" warning.
- Content script: registered with `scripting.registerContentScripts` only after the grant
  (and removed when it is revoked). It handles Alt/Option-click bypass, magnet clicks and
  selection links, ignores synthetic (untrusted) events, and reads no page data except the
  clicked link and the selected links. Without host access these three features are off.

## Native host manifests

`torust browser install` writes these files. `native-host/` has reference copies, with
`TORUST_PATH` standing in for the path the browser runs. Browsers can't pass extra arguments
such as `native-host`, so `path` must be one of these:

- a small launcher script that runs `exec /abs/path/torust native-host "$@"` (a `.bat` on
  Windows), or
- the `torust` binary itself, if it switches to host mode when its first argument starts with
  `chrome-extension://` or ends in `.json`.

Chrome passes the caller origin as an argument. Firefox passes the manifest path and the
add-on ID. The host ignores both.

Per-user manifest locations:

| Browser | macOS | Linux |
|---|---|---|
| Chrome | `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/` | `~/.config/google-chrome/NativeMessagingHosts/` |
| Chromium | `~/Library/Application Support/Chromium/NativeMessagingHosts/` | `~/.config/chromium/NativeMessagingHosts/` |
| Edge | `~/Library/Application Support/Microsoft Edge/NativeMessagingHosts/` | `~/.config/microsoft-edge/NativeMessagingHosts/` |
| Brave | `~/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts/` | `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/` |
| Firefox | `~/Library/Application Support/Mozilla/NativeMessagingHosts/` | `~/.mozilla/native-messaging-hosts/` |

Windows uses registry keys instead. Each key's default value is the full path to the JSON
manifest:

- Chrome: `HKCU\Software\Google\Chrome\NativeMessagingHosts\dev.mhdibrahimcn.torust`
- Edge: `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\dev.mhdibrahimcn.torust`
- Firefox: `HKCU\Software\Mozilla\NativeMessagingHosts\dev.mhdibrahimcn.torust`

## Extension key

Chromium computes the extension ID from the `key` field in `extension/chrome/manifest.json`.
That field holds only the public key. The private key is not in this repository. Keep it
outside the repo. It is needed only to self-sign a `.crx`, and the Chrome Web Store re-signs
uploads anyway.

To check the ID:

```sh
node -e 'const k=require("./extension/chrome/manifest.json").key;
const h=require("crypto").createHash("sha256").update(Buffer.from(k,"base64")).digest("hex").slice(0,32);
console.log([...h].map(c=>String.fromCharCode(97+parseInt(c,16))).join(""))'
```
