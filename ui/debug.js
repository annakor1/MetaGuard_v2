/* MetaGuard temporary debug harness.
 * Loads BEFORE main.js. Survives even if main.js fails to parse/load.
 * Visible log panel: bottom-left. Toggle: Ctrl+Shift+D. Persisted in localStorage.
 */
(function () {
  "use strict";
  var MAX = 400;
  var KEY = "mg.debuglog";
  var buf = [];
  try { buf = JSON.parse(localStorage.getItem(KEY) || "[]"); if (!Array.isArray(buf)) buf = []; } catch (e) { buf = []; }
  buf = buf.slice(-MAX);

  function fmtVal(v) {
    if (typeof v === "string") return v;
    if (v instanceof Error) return v.name + ": " + v.message + (v.stack ? "\n" + String(v.stack).split("\n").slice(0, 3).join("\n") : "");
    if (v instanceof Event) {
      var t = v.target;
      return "event[" + v.type + "] target=" + elDesc(t);
    }
    try { return JSON.stringify(v, function (k, x) {
      if (x instanceof Error) return x.message;
      if (typeof x === "function") return "[fn]";
      return x;
    }); } catch (e) { return String(v); }
  }
  function elDesc(el) {
    if (!el || !el.tagName) return String(el);
    var s = el.tagName.toLowerCase();
    if (el.id) s += "#" + el.id;
    var cls = (el.className && typeof el.className === "string") ? el.className.trim() : "";
    if (cls) s += "." + cls.split(/\s+/).slice(0, 3).join(".");
    return s;
  }
  function ts() {
    var d = new Date();
    return String(d.getHours()).padStart(2, "0") + ":" + String(d.getMinutes()).padStart(2, "0") + ":" + String(d.getSeconds()).padStart(2, "0") + "." + String(d.getMilliseconds()).padStart(3, "0");
  }
  function persist() {
    try { localStorage.setItem(KEY, JSON.stringify(buf.slice(-MAX))); } catch (e) { /* ignore */ }
  }
  function render() {
    if (!panelBody) return;
    panelBody.textContent = buf.join("\n");
    panelBody.scrollTop = panelBody.scrollHeight;
  }

  function log() {
    var line = ts() + " " + Array.prototype.map.call(arguments, fmtVal).join(" ");
    buf.push(line);
    if (buf.length > MAX) buf = buf.slice(-MAX);
    persist();
    if (panelBody) render();
    try { console.log("[MGDBG]", line); } catch (e) {}
  }

  /* ---------- visible panel ---------- */
  var panel, panelBody;
  function buildPanel() {
    var style = document.createElement("style");
    style.textContent = [
      "#mgDebugPanel{position:fixed;left:0;bottom:0;width:min(560px,100vw);max-height:40vh;z-index:2147483647;",
      "background:rgba(10,12,16,.94);color:#9fe08f;font:11px/1.45 ui-monospace,Menlo,Consolas,monospace;",
      "border-top:2px solid #6a98c2;box-shadow:0 -4px 16px rgba(0,0,0,.5);display:flex;flex-direction:column;}",
      "#mgDebugPanel.collapsed{max-height:26px;}",
      "#mgDebugHead{display:flex;gap:8px;align-items:center;padding:3px 8px;background:#14181f;color:#cfe3f5;cursor:pointer;user-select:none;flex:0 0 auto;}",
      "#mgDebugHead b{color:#8fc7ff;font-weight:600;}",
      "#mgDebugHead .sp{flex:1;}",
      "#mgDebugBody{margin:0;padding:4px 8px;overflow:auto;white-space:pre-wrap;word-break:break-word;flex:1 1 auto;}",
      "#mgDebugPanel .dbtn{background:#1f2733;color:#cfe3f5;border:1px solid #3a4a5e;border-radius:4px;padding:1px 6px;font:inherit;cursor:pointer;}",
    ].join("");
    document.head.appendChild(style);

    panel = document.createElement("div");
    panel.id = "mgDebugPanel";
    var head = document.createElement("div");
    head.id = "mgDebugHead";
    head.innerHTML = "<b>MG DEBUG</b><span class='sp'></span>";
    var btnCopy = document.createElement("button"); btnCopy.className = "dbtn"; btnCopy.textContent = "копировать";
    var btnClear = document.createElement("button"); btnClear.className = "dbtn"; btnClear.textContent = "очистить";
    var btnHide = document.createElement("button"); btnHide.className = "dbtn"; btnHide.textContent = "—";
    head.appendChild(btnCopy); head.appendChild(btnClear); head.appendChild(btnHide);
    panelBody = document.createElement("pre");
    panelBody.id = "mgDebugBody";
    panel.appendChild(head);
    panel.appendChild(panelBody);
    document.body.appendChild(panel);

    btnHide.addEventListener("click", function (e) { e.stopPropagation(); panel.classList.toggle("collapsed"); btnHide.textContent = panel.classList.contains("collapsed") ? "▲" : "—"; });
    btnClear.addEventListener("click", function (e) { e.stopPropagation(); buf = []; persist(); render(); });
    btnCopy.addEventListener("click", function (e) {
      e.stopPropagation();
      var text = buf.join("\n");
      var done = function () { btnCopy.textContent = "✓"; setTimeout(function () { btnCopy.textContent = "копировать"; }, 1200); };
      if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(text).then(done, function () {});
      else { var ta = document.createElement("textarea"); ta.value = text; document.body.appendChild(ta); ta.select(); try { document.execCommand("copy"); done(); } catch (err) {} ta.remove(); }
    });
    head.addEventListener("click", function () { panel.classList.toggle("collapsed"); btnHide.textContent = panel.classList.contains("collapsed") ? "▲" : "—"; });
    render();
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", buildPanel);
  } else {
    buildPanel();
  }

  /* ---------- error hooks ---------- */
  window.addEventListener("error", function (e) {
    log("❌ window.onerror:", e.message, "@", e.filename ? (e.filename.split("/").pop() + ":" + e.lineno + ":" + e.colno) : "?", e.error ? (e.error.stack || "") : "");
  }, true);
  window.addEventListener("unhandledrejection", function (e) {
    var r = e.reason;
    log("❌ unhandledrejection:", r && r.message ? r.message : String(r), r && r.stack ? (r.stack || "").split("\n").slice(0, 4).join("\n") : "");
  });

  /* ---------- log every click (capture phase, before any handler) ---------- */
  document.addEventListener("click", function (e) {
    var t = e.target;
    var cs = t && t.computedStyleMap ? null : null;
    var pe = "";
    try { pe = t ? getComputedStyle(t).pointerEvents : ""; } catch (err) {}
    var dis = t && "disabled" in t ? (t.disabled ? " DISABLED" : "") : "";
    var hit = "";
    try {
      var top = t && document.elementFromPoint(e.clientX, e.clientY);
      hit = (top === t) ? "hit:self" : ("hit:" + elDesc(top) + (top && top !== t ? " ← ПЕРЕКРЫВАЕТ!" : ""));
    } catch (err) { hit = "hit:?"; }
    log("🖱 click", elDesc(t), dis, "pointerEvents=" + pe, hit);
  }, true);

  /* ---------- environment + main.js watchdog ---------- */
  log("debug.js loaded. UA:", navigator.userAgent);
  log("viewport:", window.innerWidth + "x" + window.innerHeight, "dpr:", window.devicePixelRatio);
  try {
    var desc = Object.getOwnPropertyDescriptor(window, "isTauri");
    log("probe: window.isTauri desc =", desc ? ("configurable=" + desc.configurable + " writable=" + desc.writable + " typeof=" + typeof desc.value) : "отсутствует (none)");
  } catch (e) { log("probe desc fail:", String(e)); }
  try {
    var s = document.createElement("script");
    s.textContent = "let __mg_probe_isTauri__ = 1;";
    document.head.appendChild(s);
    s.remove();
    log("probe: let __mg_probe_isTauri__ — OK");
  } catch (e) { log("probe: let __mg_probe_isTauri__ FAIL:", e.message || e); }
  try {
    var s2 = document.createElement("script");
    s2.textContent = "let isTauri = 1;";
    document.head.appendChild(s2);
    s2.remove();
    log("probe: let isTauri — OK (конфликта нет)");
  } catch (e) { log("probe: let isTauri — FAIL:", e.message || e, "← вот что валит main.js"); }
  try {
    var frame = document.createElement("iframe");
    frame.style.display = "none";
    document.body.appendChild(frame);
    var builtin = new Set(frame.contentWindow ? Object.getOwnPropertyNames(frame.contentWindow) : []);
    frame.remove();
    var nonConfig = Object.getOwnPropertyNames(window).filter(function (n) {
      if (builtin.has(n)) return false;
      try { var d = Object.getOwnPropertyDescriptor(window, n); return d && !d.configurable; } catch (e) { return false; }
    });
    log("probe: не-базовые non-configurable глобалы:", nonConfig.join(", ") || "(нет)");
  } catch (e) { log("probe globals fail:", String(e)); }
  window.MGDebug = { log: log };
  setTimeout(function () {
    if (!window.__MG_MAIN_OK) {
      log("❌ main.js НЕ выполнился: синтаксическая ошибка или не загрузился (см. window.onerror выше)");
    } else {
      log("✓ main.js выполнился полностью");
    }
    if (!window.__TAURI__) log("· window.__TAURI__ отсутствует (браузерный режим?)");
    else log("· window.__TAURI__ есть; invoke:", typeof (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke));
  }, 1200);
})();
