// Starts Fileflop's page: loads the WebAssembly and hands it the canvas.

// This version's mark ("?v=…", put in the page by the server). The script and the WebAssembly are asked for with
// it, so a browser or a proxy that kept the script of an older version never brings it together with a newer
// WebAssembly (they only work as a pair).
const VERSION = new URL(import.meta.url).search;

const loading = document.getElementById("loading");
const say = (text) => { document.getElementById("loading-text").textContent = text; loading.style.display = "flex"; };

// Where files dragged in from the computer are held, so they can be dropped onto one folder.
// (The browser tells nobody else where the pointer is during such a drag.)
for (const kind of ["dragover", "drop"]) {
  window.addEventListener(kind, (e) => { window.fileflopDragAt = [e.clientX, e.clientY]; }, true);
}

// A folder dragged in from the computer: the browser hands the page only the folder itself, not what is in
// it. So a drop that holds a folder is read here (every file with its path, "Trip/Day 1/a.jpg") and handed
// to the page (window.fileflopFolderDropped, set by the page) as it is found: at once with nothing (the card
// says the folder is being read), then what was found every fifth of a second, which the page starts sending,
// and last with how many things couldn't be read. The page's own handling of the drop is skipped, so nothing
// is uploaded twice. A drop of files only is left to the page.
let drops = 0;
window.addEventListener("drop", (e) => {
  const items = e.dataTransfer ? Array.from(e.dataTransfer.items || []) : [];
  const entries = items.filter((i) => i.kind === "file" && i.webkitGetAsEntry).map((i) => i.webkitGetAsEntry()).filter(Boolean);
  if (!entries.some((en) => en.isDirectory) || typeof window.fileflopFolderDropped !== "function") return;
  e.preventDefault();
  e.stopImmediatePropagation();
  // (The page was shown files hovering; it never sees this drop, so it is told they left.)
  const canvas = document.getElementById("fileflop");
  if (canvas) canvas.dispatchEvent(new DragEvent("dragleave", { bubbles: true }));
  const drop = ++drops;
  const top = entries.find((en) => en.isDirectory).name;
  let [paths, files, unread, told] = [[], [], 0, 0];
  const tell = (last) => {
    window.fileflopFolderDropped(drop, top, paths, files, last ? unread : 0, last);
    [paths, files, told] = [[], [], Date.now()];
  };
  const file = (entry) => new Promise((ok, no) => entry.file(ok, no));
  const read = async (entry, under) => {
    if (entry.isFile) {
      try {
        const f = await file(entry);
        paths.push(under + entry.name);
        files.push(f);
      } catch (_) { unread += 1; }
      return;
    }
    if (!entry.isDirectory) return;
    const here = under + entry.name + "/";
    const reader = entry.createReader();
    const folders = [];
    for (;;) {
      let some;
      try { some = await new Promise((ok, no) => reader.readEntries(ok, no)); } catch (_) { unread += 1; break; }
      if (!some.length) break;
      // (The files of each part the browser hands over are asked for together: one at a time is slow.)
      const got = await Promise.all(some.filter((f) => f.isFile).map((f) => file(f).then((x) => [here + f.name, x], () => null)));
      for (const g of got) {
        if (g) { paths.push(g[0]); files.push(g[1]); } else unread += 1;
      }
      folders.push(...some.filter((d) => d.isDirectory));
      if (Date.now() - told > 200) tell(false);
    }
    for (const inside of folders) await read(inside, here);
  };
  tell(false);
  (async () => {
    for (const entry of entries) await read(entry, "");
    tell(true);
  })();
}, true);

// In an open pad, the text editor and a text file looked at, Ctrl+F (Cmd+F on a Mac) and F3 are Fileflop's
// own find: the browser's stays shut. The key still reaches the page.
window.addEventListener("keydown", (e) => {
  if (!window.fileflopOwnFind) return;
  if (((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "f") || e.key === "F3") e.preventDefault();
}, true);

// A file manager may include a plain-text copy of the filenames. Rich text from
// documents and spreadsheets often includes an image too: leave that paste alone.
window.addEventListener("paste", (e) => {
  if (!window.fileflopTakesPaste || typeof window.fileflopFilesPasted !== "function" || !e.clipboardData) return;
  const data = e.clipboardData;
  const types = Array.from(data.types || []);
  if (types.includes("text/plain") && types.includes("text/html")) return;
  const files = Array.from(data.files || []);
  if (!files.length) {
    for (const item of data.items || []) {
      const file = item.kind === "file" && item.getAsFile();
      if (file) files.push(file);
    }
  }
  if (!files.length) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  window.fileflopFilesPasted(files);
}, true);

// A new file that opens in a tab of its own. A browser lets a tab open only during the person's own click or
// key, not when the server answers later: so it is opened at once, says it is waiting, and the page sends it on
// (net.rs, WaitTab). Null when the browser blocks it.
window.fileflopWaitTab = (words, paper, ink) => {
  const tab = window.open("", "_blank");
  if (!tab) return null;
  // (Nothing shown in it later can reach back to this page.)
  tab.opener = null;
  tab.document.title = words;
  Object.assign(tab.document.body.style, { margin: "0", height: "100vh", display: "flex", alignItems: "center", justifyContent: "center", background: paper, color: ink, font: "15px system-ui, sans-serif" });
  tab.document.body.textContent = words;
  return tab;
};

// Copying a text that is known only after the click (a sharing link the server makes first): the clipboard is
// promised during the click itself, as Safari wants, and filled when the text comes (fileflopCopyNow(text), or
// null: nothing is copied). When the promise isn't taken, the text is written the usual way when it comes.
let copySoon = null;
window.fileflopCopySoon = () => {
  if (copySoon) copySoon.refuse(new Error("replaced"));
  copySoon = null;
  if (!window.ClipboardItem || !navigator.clipboard || !navigator.clipboard.write) return false;
  let give, refuse;
  const text = new Promise((res, rej) => { give = res; refuse = rej; });
  text.catch(() => {});
  try {
    const item = new ClipboardItem({ "text/plain": text.then((t) => new Blob([t], { type: "text/plain" })) });
    copySoon = { give, refuse, written: navigator.clipboard.write([item]).then(() => true, () => false) };
    return true;
  } catch (e) {
    return false;
  }
};
window.fileflopCopyNow = (t) => {
  const c = copySoon;
  copySoon = null;
  if (!c) return;
  if (t === null) return c.refuse(new Error("nothing to copy"));
  c.give(t);
  c.written.then((ok) => { if (!ok && navigator.clipboard) navigator.clipboard.writeText(t).catch(() => {}); });
};

// Uploads go with XMLHttpRequest, which (unlike fetch) tells how much has been sent. Called by the page
// (net.rs, send_with_progress): progress(bytes sent), done(status, answer); status 0: the server couldn't be
// reached. The request's stop() ends it, and nothing is called after.
window.fileflopSend = (url, header, value, body, progress, done) => {
  const x = new XMLHttpRequest();
  let over = false;
  const end = (status, text) => { if (!over) { over = true; done(status, text); } };
  x.open("POST", url);
  x.setRequestHeader(header, value);
  x.responseType = "text";
  x.upload.onprogress = (e) => { if (!over) progress(e.loaded); };
  x.onload = () => end(x.status, x.responseText);
  x.onerror = () => end(0, "");
  x.onabort = () => end(0, "");
  x.stop = () => { over = true; x.abort(); };
  x.send(body);
  return x;
};

// A picture the server drew (a thumbnail or a preview, PNG or JPEG: `type` is its content type), read by the
// browser's own decoder, which works away from the page's thread, instead of by the page's code. Called by the
// page (net.rs, browser_decode); gives [width, height, RGBA bytes not premultiplied], or null when the browser
// can't, and the page reads it itself.
window.fileflopDecode = async (bytes, type) => {
  if (typeof createImageBitmap !== "function") return null;
  try {
    const bitmap = await createImageBitmap(new Blob([bytes], { type }), { premultiplyAlpha: "none", colorSpaceConversion: "none" });
    const [w, h] = [bitmap.width, bitmap.height];
    const canvas = typeof OffscreenCanvas === "function" ? new OffscreenCanvas(w, h) : Object.assign(document.createElement("canvas"), { width: w, height: h });
    const g = canvas.getContext("2d", { willReadFrequently: true });
    g.drawImage(bitmap, 0, 0);
    bitmap.close();
    const data = g.getImageData(0, 0, w, h).data;
    return [w, h, new Uint8Array(data.buffer, data.byteOffset, data.byteLength)];
  } catch (_) {
    return null;
  }
};

// The editors ("Edit in …") are big programs, up to 25 MB on the line: they are fetched into the browser's cache
// once Fileflop's own page is up, one at a time, so opening a file later starts its editor at once. Their names
// change with their contents, so what is in the cache already isn't asked of the server again. Called by the page
// (net.rs, fetch_editors) with the editors' folders. Opening an editor comes first: any other download stops for
// a while (net.rs, editor_opened). Nothing is fetched ahead where the person asked their browser to save data.
{
  const PAUSE = 60000;
  let folders = null;
  let now = null;
  let resting = 0;
  const last = () => { try { return localStorage.getItem("fileflop-last-editor") || ""; } catch (_) { return ""; } };

  const fetchOne = async (address, signal) => {
    const asked = { credentials: "same-origin", mode: "same-origin", signal };
    try {
      const kept = await fetch(address, { ...asked, cache: "only-if-cached" });
      if (kept.ok) {
        await kept.body.cancel();
        return;
      }
    } catch (_) {
      if (signal.aborted) return;
    }
    const r = await fetch(address, { ...asked, priority: "low" });
    if (!r.ok) throw new Error(String(r.status));
    // (Read to the end, which puts it in the cache, and kept nowhere else.)
    const reader = r.body.getReader();
    while (!(await reader.read()).done);
  };

  const run = async () => {
    if (now || !folders) return;
    // (The one opened last first, then those for letters and PDFs, which are opened most.)
    const rank = (f) => [last(), "wordcraft", "pdfcraft", f].indexOf(f);
    for (const folder of [...folders].sort((a, b) => rank(a) - rank(b))) {
      if (Date.now() < resting) break;
      now = { folder, stop: new AbortController() };
      const signal = now.stop.signal;
      try {
        const base = new URL("/editors/" + folder + "/", location.origin);
        const page = await fetch(base, { credentials: "same-origin", signal });
        if (!page.ok) continue;
        const links = new DOMParser().parseFromString(await page.text(), "text/html").querySelectorAll('link[rel="preload"], link[rel="modulepreload"]');
        for (const link of links) {
          const address = new URL(link.getAttribute("href"), base);
          if (address.href.startsWith(base.href)) await fetchOne(address, signal);
        }
      } catch (_) { /* (Stopped, or not reached: the editor fetches it when it is opened.) */ }
    }
    now = null;
  };

  window.fileflopFetchEditors = (list) => {
    if (folders || (navigator.connection && navigator.connection.saveData)) return;
    folders = list;
    setTimeout(run, 2000);
  };

  window.fileflopEditorOpened = (folder) => {
    try { localStorage.setItem("fileflop-last-editor", folder); } catch (_) { /* (only the order) */ }
    if (now && now.folder === folder) return;
    resting = Date.now() + PAUSE;
    if (now) now.stop.abort();
    setTimeout(run, PAUSE + 100);
  };
}

// The file this page has open (`said`, JSON from the page: net.rs, holds_open) is told to the server, so others who
// may see the file see who is in it. Repeated here and not by the page's own drawing, which rests while the tab is
// in the background. Looking through pictures quickly tells nothing: a file has to stay open a second.
{
  let body = "";
  let header = "";
  let me = "";
  let wait = 0;
  let told = false;
  const tell = (text, last) => {
    fetch("/api/open", { method: "POST", credentials: "same-origin", keepalive: last, headers: { [header]: me, "Content-Type": "application/json" }, body: text }).catch(() => {});
  };
  const holds = () => body && JSON.parse(body).path;
  const again = () => {
    if (holds()) { told = true; tell(body, false); }
    else if (told) { told = false; tell("{}", false); }
  };
  window.fileflopHoldsOpen = (said, name, page) => {
    [body, header, me] = [said, name, page];
    clearTimeout(wait);
    wait = setTimeout(again, holds() ? 1000 : 0);
  };
  setInterval(() => { if (told) again(); }, 20000);
  document.addEventListener("visibilitychange", () => { if (told && !document.hidden) again(); });
  window.addEventListener("pagehide", () => { if (told) tell("{}", true); });
  window.addEventListener("pageshow", (e) => { if (e.persisted && told) again(); });
}

// Every place has an address after "#" (plan 052, address.rs): the page says where it is (fileflopAddress: a new
// entry, or the one shown changed), and the browser's back and forward, or an address typed into this tab, are
// handed back to it (window.fileflopWentTo, set by the page). What follows "#" never goes to the server. Through a
// sign-in at the organisation's provider it is kept in this tab's sessionStorage, for ten minutes, and put back.
{
  const KEPT = "fileflop-address";
  try {
    const kept = JSON.parse(sessionStorage.getItem(KEPT) || "null");
    sessionStorage.removeItem(KEPT);
    if (kept && typeof kept.hash === "string" && kept.hash.startsWith("#/") && kept.hash.length <= 2001
        && Date.now() - kept.at < 600000 && !location.hash) {
      history.replaceState(history.state, "", location.pathname + location.search + kept.hash);
    }
  } catch (_) { /* (only where the page opens) */ }
  window.fileflopKeepAddress = () => {
    try {
      if (location.hash.startsWith("#/")) sessionStorage.setItem(KEPT, JSON.stringify({ hash: location.hash, at: Date.now() }));
    } catch (_) { /* (the page opens at the top) */ }
  };
  window.fileflopAddress = (hash, push) => {
    if (location.hash === hash) return;
    if (push) history.pushState(null, "", hash);
    else history.replaceState(null, "", hash);
  };
  window.fileflopForgetAddress = () => history.replaceState(null, "", location.pathname + location.search);
  window.addEventListener("popstate", () => {
    if (typeof window.fileflopWentTo === "function") window.fileflopWentTo(location.hash);
  });
}

// Videos, sound and PDFs in the viewer (plan 055, media.rs): the browser's own <video>, <audio> or <iframe>, laid
// over the canvas where the page says (fileflopMediaBox: CSS pixels, hidden while a dialog or menu is open). One at
// a time; fileflopMedia(JSON) says what to show, null removes it. A sound file after another reuses the player
// (its volume, and "play the folder" starts the next at once). Only the server's own addresses are shown: a PDF
// in a frame comes as application/pdf, framed by this page alone. What happens is handed back through
// fileflopMediaNews ([address, "failed" | "ended" | "escape"]), and the page is woken (fileflopMediaWake).
// The volume is kept in this browser.
{
  let shown = null;
  let news = [];
  const kept = (key, none) => { try { const v = localStorage.getItem(key); return v === null ? none : v; } catch (_) { return none; } };
  const keep = (key, value) => { try { localStorage.setItem(key, value); } catch (_) { /* (only a convenience) */ } };
  const tell = (s, what) => {
    if (s.gone) return;
    news.push([s.src, what]);
    if (typeof window.fileflopMediaWake === "function") window.fileflopMediaWake();
  };
  const own = (address) => typeof address === "string" && address.startsWith("/api/") && !address.includes("//");
  const canvas = () => document.getElementById("fileflop");

  const drop = () => {
    if (!shown) return;
    const s = shown;
    shown = null;
    s.gone = true;
    if (s.wrap.contains(document.activeElement) && canvas()) canvas().focus();
    if (s.kind !== "pdf") {
      s.el.pause();
      s.el.removeAttribute("src");
      try { s.el.load(); } catch (_) { /* (only to let go of the file) */ }
    }
    s.wrap.remove();
  };

  // The keys while the player has them: space plays and pauses, the arrows go back and on 5 seconds, F is
  // the whole screen, Esc hands the keys back to the page (and closes the viewer there).
  const keys = (s) => (e) => {
    const v = s.el;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "Escape") {
      if (document.fullscreenElement) return;
      e.preventDefault();
      if (canvas()) canvas().focus();
      tell(s, "escape");
    } else if (e.key === " " || e.key === "k") {
      e.preventDefault();
      e.stopPropagation();
      if (v.paused) v.play().catch(() => {}); else v.pause();
    } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      e.stopPropagation();
      v.currentTime = Math.max(0, v.currentTime + (e.key === "ArrowLeft" ? -5 : 5));
    } else if ((e.key === "f" || e.key === "F") && s.kind === "video") {
      e.preventDefault();
      e.stopPropagation();
      if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
      else if (v.requestFullscreen) v.requestFullscreen().catch(() => {});
      else if (v.webkitEnterFullscreen) v.webkitEnterFullscreen();
    }
  };

  const make = (want) => {
    const wrap = document.createElement("div");
    wrap.style.cssText = "position:absolute;left:0;top:0;width:0;height:0;visibility:hidden;overflow:hidden;z-index:1;"
      + (want.kind === "audio" ? "" : "border-radius:14px;");
    const s = { kind: want.kind, src: want.src, wrap, el: null, gone: false };
    if (want.kind === "pdf") {
      const f = document.createElement("iframe");
      f.title = want.title || "";
      f.referrerPolicy = "no-referrer";
      f.style.cssText = "border:0;width:100%;height:100%;display:block;background:#fff;";
      f.src = want.src;
      s.el = f;
    } else {
      const m = document.createElement(want.kind === "video" ? "video" : "audio");
      m.controls = true;
      m.preload = "metadata";
      m.playsInline = true;
      m.title = want.title || "";
      m.style.cssText = "width:100%;height:100%;display:block;outline:none;" + (want.kind === "video" ? "background:#000;" : "");
      if (want.poster && own(want.poster)) m.poster = want.poster;
      const volume = parseFloat(kept("fileflop-volume", "1"));
      m.volume = Number.isFinite(volume) ? Math.min(1, Math.max(0, volume)) : 1;
      m.muted = kept("fileflop-muted", "0") === "1";
      m.addEventListener("volumechange", () => { keep("fileflop-volume", String(m.volume)); keep("fileflop-muted", m.muted ? "1" : "0"); });
      m.addEventListener("error", () => tell(s, "failed"));
      // (A film whose picture the browser can't read plays only its sound: that is no playing either.)
      m.addEventListener("loadedmetadata", () => { if (s.kind === "video" && m.videoWidth === 0) tell(s, "failed"); });
      m.addEventListener("ended", () => tell(s, "ended"));
      wrap.addEventListener("keydown", keys(s), true);
      m.src = want.src;
      if (want.autoplay) m.play().catch(() => {});
      s.el = m;
    }
    wrap.appendChild(s.el);
    document.body.appendChild(wrap);
    shown = s;
  };

  window.fileflopMedia = (said) => {
    const want = said ? JSON.parse(said) : null;
    if (!want || !own(want.src)) return drop();
    if (shown && shown.kind === want.kind && shown.src === want.src) return;
    if (shown && shown.kind === "audio" && want.kind === "audio") {
      shown.src = want.src;
      shown.el.title = want.title || "";
      shown.el.src = want.src;
      if (want.autoplay) shown.el.play().catch(() => {});
      return;
    }
    drop();
    make(want);
  };

  window.fileflopMediaBox = (left, top, width, height, visible) => {
    if (!shown) return;
    const st = shown.wrap.style;
    if (!visible) {
      st.visibility = "hidden";
      // (The keys go back to the page, to the dialog or menu now over it.)
      if (shown.wrap.contains(document.activeElement) && canvas()) canvas().focus();
      return;
    }
    [st.left, st.top, st.width, st.height] = [left, top, width, height].map((n) => n + "px");
    st.visibility = "visible";
  };

  // Subtitles found beside a video, as cues ([[start, end, text], …] per track); the first is shown.
  window.fileflopMediaTracks = (src, said) => {
    if (!shown || shown.src !== src || shown.kind !== "video" || typeof VTTCue !== "function") return;
    JSON.parse(said).forEach((t, i) => {
      const track = shown.el.addTextTrack("subtitles", t.label, t.lang || "");
      for (const [start, end, text] of t.cues) {
        try { track.addCue(new VTTCue(start, end, text)); } catch (_) { /* (one cue the browser won't take) */ }
      }
      track.mode = i === 0 ? "showing" : "disabled";
    });
  };

  window.fileflopMediaDo = (what) => {
    if (!shown || shown.kind === "pdf") return;
    if (what === "toggle") {
      if (shown.el.paused) shown.el.play().catch(() => {}); else shown.el.pause();
    }
  };

  // Files dragged in from the computer pass through the player to the page beneath, which takes the drop.
  const through = (on) => { if (shown) shown.wrap.style.pointerEvents = on ? "none" : ""; };
  window.addEventListener("dragenter", (e) => {
    if (e.dataTransfer && Array.from(e.dataTransfer.types || []).includes("Files")) through(true);
  }, true);
  window.addEventListener("dragleave", (e) => { if (!e.relatedTarget) through(false); }, true);
  window.addEventListener("drop", () => through(false), true);
  window.addEventListener("dragend", () => through(false), true);

  window.fileflopMediaNews = () => {
    if (!news.length) return null;
    const said = JSON.stringify(news);
    news = [];
    return said;
  };
}

// While an upload is on its way, or a drawing isn't saved (the page sets the flags), leaving or reloading asks first.
window.addEventListener("beforeunload", (e) => {
  if (window.fileflopUploading || window.fileflopUnsaved) { e.preventDefault(); e.returnValue = ""; }
});

// A tab left open keeps running the version it was opened with, while the server moves on: what is new doesn't
// work there until a reload. The page's mark is looked at when the tab is come back to, and now and then; never
// reloaded by itself, for something may be half written.
// Whether something typed is still on its way to the server (set once the page runs).
let unsaved = () => false;
if (VERSION) {
  const words = {
    en: ["Fileflop has been updated.", "Reload", "Close", "What you typed isn't saved yet."],
    nl: ["Fileflop is bijgewerkt.", "Herladen", "Sluiten", "Wat je typte is nog niet bewaard."],
    de: ["Fileflop wurde aktualisiert.", "Neu laden", "Schließen", "Das Getippte ist noch nicht gespeichert."],
    fr: ["Fileflop a été mis à jour.", "Recharger", "Fermer", "Votre saisie n’est pas encore enregistrée."],
    es: ["Fileflop se ha actualizado.", "Recargar", "Cerrar", "Lo que escribiste aún no se ha guardado."],
  };
  let asked = 0, bar, latest, dismissed;
  const show = () => {
    const [text, reload, shut, notYet] = words[document.documentElement.lang] || words.en;
    bar = document.createElement("div");
    bar.setAttribute("role", "status");
    bar.style.cssText = "position:fixed;left:8px;right:8px;top:12px;margin:0 auto;width:fit-content;box-sizing:border-box;"
      + "z-index:1000;display:flex;flex-wrap:wrap;justify-content:center;gap:8px 12px;align-items:center;"
      + "padding:8px 8px 8px 16px;border-radius:10px;background:#1c2030;color:#fff;"
      + "box-shadow:0 4px 18px rgba(0,0,0,.35);font:14px system-ui,sans-serif;text-align:center";
    // (A press on the notice leaves the keyboard where it is, in the pad.)
    bar.addEventListener("mousedown", e => e.preventDefault());
    const said = document.createElement("span");
    said.textContent = text;
    const button = document.createElement("button");
    button.textContent = reload;
    button.style.cssText = "border:0;border-radius:6px;padding:6px 14px;font:inherit;cursor:pointer;background:#fff;color:#1c2030";
    // What was typed last is sent first. When that doesn't work, it says so, and the next press reloads anyway.
    let anyway = false, waiting = false;
    button.onclick = async () => {
      if (waiting) return;
      waiting = true;
      const until = Date.now() + 8000;
      // (A moment first: the last keys may not have been taken in yet.)
      do await new Promise(done => setTimeout(done, 100));
      while (!anyway && unsaved() && Date.now() < until);
      waiting = false;
      if (!anyway && unsaved()) {
        anyway = true;
        said.textContent = notYet;
        return;
      }
      location.reload();
    };
    // (Can be put away: it lies over the top line, and the person may want to finish first.)
    const close = document.createElement("button");
    close.textContent = "×";
    close.setAttribute("aria-label", shut);
    close.style.cssText = "border:0;background:none;color:inherit;font:20px/1 system-ui,sans-serif;cursor:pointer;padding:2px 6px";
    close.onclick = () => {
      // (Closed with the keyboard: back to the page.)
      if (bar.contains(document.activeElement)) document.getElementById("fileflop").focus();
      dismissed = latest;
      bar.remove();
      bar = undefined;
    };
    // (The two stay together when the notice wraps.)
    const both = document.createElement("span");
    both.style.cssText = "display:flex;gap:6px;align-items:center";
    both.append(button, close);
    bar.append(said, both);
    document.body.append(bar);
  };
  const look = async () => {
    if (document.hidden || Date.now() - asked < 30000) return;
    asked = Date.now();
    let mark;
    try {
      const answer = await fetch("/", { cache: "no-cache" });
      if (answer.ok) mark = (await answer.text()).match(/\/start\.js(\?v=[0-9a-f]+)"/)?.[1];
    } catch { return; }
    if (!mark || mark === VERSION) return;
    latest = mark;
    // Put away for this update; a later one is told again.
    if (!bar && mark !== dismissed) show();
  };
  window.addEventListener("focus", look);
  document.addEventListener("visibilitychange", look);
  setInterval(look, 5 * 60000);
}

try {
  const { default: init, WebHandle, PasteTrouble } = await import("./fileflop_web.js" + VERSION);
  await init({ module_or_path: new URL("./fileflop_web_bg.wasm" + VERSION, import.meta.url) });
  const handle = new WebHandle();
  await handle.start(document.getElementById("fileflop"));
  unsaved = () => handle.pad_unsaved();
  // Right-click in a pad pastes. eframe suppresses every canvas menu: the browser's own is let through on Shift,
  // and when the clipboard can't be read (then the page says why, and which keys paste).
  // Firefox and Safari have no clipboard-read permission query and may show a Paste button.
  let clipboardPermission;
  navigator.permissions?.query({ name: "clipboard-read" }).then(p => { clipboardPermission = p; }).catch(() => {});
  const mac = /Mac/.test(navigator.platform);
  const trouble = () => !navigator.clipboard?.readText ? PasteTrouble.Unavailable
    : clipboardPermission?.state === "denied" ? PasteTrouble.Blocked : undefined;
  // Everything happens at the menu event. It comes at the press or at the release, by system and setting; a read
  // started at the press is lost where the browser's Paste button then takes the release and the menu event.
  document.getElementById("fileflop").addEventListener("contextmenu", e => {
    // Only the right button: on a Mac, Ctrl + click and Ctrl + drag stay what they were.
    if (!e.isTrusted || e.button !== 2 || (mac && e.ctrlKey)) return;
    const click = handle.pad_click(e.clientX, e.clientY);
    if (!click) return;
    e.stopImmediatePropagation();
    const why = trouble();
    if (e.shiftKey || why !== undefined) {
      // The browser's menu opens. Without Shift, the person asked for a paste: say why there was none.
      click.free();
      if (!e.shiftKey) handle.pad_trouble(why);
      return;
    }
    e.preventDefault();
    // A question or a Paste button of the browser can be far from the click, or not noticed: say what is wanted.
    const slow = setTimeout(() => handle.pad_trouble(PasteTrouble.Waiting), 400);
    const done = text => { clearTimeout(slow); handle.pad_paste(click, text); };
    try { navigator.clipboard.readText().then(done, () => done()); } catch { done(); }
  }, true);
  loading.style.display = "none";
  // When the page stops because of a fault, say so instead of showing a frozen picture.
  setInterval(() => {
    const message = handle.panic_message();
    if (message) say("Fileflop stopped because of a fault. Reload the page to go on. (" + message + ")");
  }, 2000);
} catch (e) {
  say("Fileflop couldn't start in this browser. It needs WebGL and WebAssembly. (" + e + ")");
}
