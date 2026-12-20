/* MetaGuard frontend (P0 redesign)
 * - Preserves existing Tauri invoke contract
 * - No backend changes, no fake write semantics
 */
const $ = (id) => document.getElementById(id);
const MGD = (...args) => { try { (window.MGDebug?.log || console.log).apply(null, ["UI", ...args]); } catch {} };
function wrapInvoke(fn) {
  if (typeof fn !== "function") return fn;
  return async (cmd, args, opts) => {
    const t0 = performance.now();
    MGD("→ invoke", cmd, args ?? {});
    try {
      const r = await fn(cmd, args, opts);
      MGD(`✓ invoke ${cmd} (${Math.round(performance.now() - t0)}ms)`);
      return r;
    } catch (e) {
      MGD(`✗ invoke ${cmd} (${Math.round(performance.now() - t0)}ms) ОШИБКА:`, String(e?.message || e));
      throw e;
    }
  };
}
function getTauri() { return window.__TAURI__ || null; }
function getInvoke() { return getTauri()?.core?.invoke || null; }
function getListen() { return getTauri()?.event?.listen || null; }
function hasTauri() { return typeof getInvoke() === "function"; }
let tauri = getTauri();
let invoke = wrapInvoke(getInvoke());
let listen = getListen();
let mgIsTauri = hasTauri();
function refreshTauri() {
  tauri = getTauri();
  invoke = wrapInvoke(getInvoke());
  listen = getListen();
  mgIsTauri = hasTauri();
  MGD("refreshTauri: mgIsTauri =", mgIsTauri, "| invoke =", typeof invoke, "| listen =", typeof listen, "| __TAURI__ =", !!window.__TAURI__);
  return mgIsTauri;
}

const params = new URLSearchParams(location.search);
const requestedView = params.get("view"); // legacy standalone: main|sensitive|cleanup

const EVENT_FILE_OPENED = "metaguard-file-opened";
const EVENT_FILE_UPDATED = "metaguard-file-updated";

const GROUP_LABELS = {
  GPS: "Геолокация",
  EXIF: "EXIF",
  XMP: "XMP",
  IPTC: "IPTC",
  Composite: "Композитные",
  File: "Файл",
  AUDIO: "Аудио",
  "Office.Core": "Документ",
  "Office.App": "Приложение",
  "Office.Custom": "Пользовательские",
  "PDF.Info": "PDF Info",
  PDF: "PDF",
  IFD1: "IFD1 (превью)",
  JFIF: "JFIF",
  JSON: "JSON / MakerNote",
  "PNG.Text": "PNG Text",
  FlashPix: "FlashPix / OLE",
  "XMP-dc": "XMP Dublin Core",
  "XMP-pdf": "XMP PDF",
  "XMP-x": "XMP Basic",
  "XMP-xmp": "XMP",
  "XMP-xmpMM": "XMP Media Management",
  "XMP-dcterms": "XMP Date Terms",
};

const state = {
  doc: null,
  tags: [],
  path: null,
  view: "metadata", // metadata | privacy
  group: "all",     // all | <groupName> | __privacy__
  search: "",
  filter: { mode: "all", sensitiveOnly: false }, // mode: all|writable|readonly
  sort: { key: "tag", dir: "asc" },
  selectedIds: new Set(),
  lastSelectedIndex: -1,
  focusedIndex: -1,
  inspectorOpen: true,
  navOpen: true,
  theme: loadPref("mg.theme", "system"),
  status: { kind: "ready", message: "Готово" },
  busy: false,
};

function loadPref(key, fallback) {
  try { return localStorage.getItem(key) || fallback; } catch { return fallback; }
}
function savePref(key, value) {
  try { localStorage.setItem(key, value); } catch { /* ignore */ }
}

function groupLabel(group) {
  return GROUP_LABELS[group] || group || "—";
}

function valueText(tag) {
  const v = tag?.value;
  if (!v) return "";
  switch (v.kind) {
    case "text":
    case "integer":
    case "float":
    case "bool":
    case "dateTime":
    case "unknown":
      return String(v.value ?? "");
    case "list":
      return (v.items || []).map((i) => String(i.value ?? "")).join(", ");
    case "binary":
      return `<binary: ${v.len ?? 0} bytes>`;
    default:
      return tag.rawValue != null ? String(tag.rawValue) : "";
  }
}

function isSensitive(tag) {
  return Array.isArray(tag?.risk) && tag.risk.length > 0;
}

function isTechnicalValue(tag) {
  const v = tag?.value;
  if (!v) return true;
  return ["integer", "float", "binary", "dateTime"].includes(v.kind);
}

function tagId(tag) {
  // Backend generates a fresh UUID per snapshot; use the stable tag coordinates
  // so selections/focus survive reloads after edits and deletions.
  return `${tag?.key?.group || ""}:${tag?.key?.name || ""}:${tag?.key?.index ?? 0}`;
}

function esc(text) {
  return String(text ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function shortPath(path, max = 96) {
  if (!path) return "";
  return path.length > max ? "…" + path.slice(path.length - max + 1) : path;
}

function visibleTags() {
  const q = state.search.trim().toLowerCase();
  let items = state.tags.filter((t) => {
    if (state.group !== "all" && state.group !== "__privacy__" && t.key.group !== state.group) return false;
    if (state.filter.sensitiveOnly && !isSensitive(t)) return false;
    if (state.filter.mode === "writable" && !t.writable) return false;
    if (state.filter.mode === "readonly" && t.writable) return false;
    if (!q) return true;
    const hay = `${t.key?.name || ""} ${t.displayName || ""} ${valueText(t)} ${groupLabel(t.key?.group)}`.toLowerCase();
    return hay.includes(q);
  });

  const dir = state.sort.dir === "desc" ? -1 : 1;
  items.sort((a, b) => {
    let av, bv;
    if (state.sort.key === "value") { av = valueText(a); bv = valueText(b); }
    else if (state.sort.key === "group") { av = groupLabel(a.key?.group); bv = groupLabel(b.key?.group); }
    else { av = a.key?.name || a.displayName || ""; bv = b.key?.name || b.displayName || ""; }
    return String(av).localeCompare(String(bv), "ru", { numeric: true, sensitivity: "base" }) * dir;
  });
  return items;
}

function selectedTags() {
  return state.tags.filter((t) => state.selectedIds.has(tagId(t)));
}

function primarySelectedTag() {
  const sel = selectedTags();
  if (sel.length === 0) return null;
  // prefer focused
  const focused = state.tags.find((t) => tagId(t) === state._focusedId);
  if (focused && state.selectedIds.has(tagId(focused))) return focused;
  return sel[sel.length - 1];
}

function setStatus(message, kind = "ready") {
  state.status = { message, kind };
  renderStatus();
}

function showToast(message, isError = false) {
  const el = $("toast");
  el.textContent = message;
  el.className = "toast " + (isError ? "error" : "ok");
  clearTimeout(showToast.timer);
  showToast.timer = setTimeout(() => el.classList.add("hidden"), 3600);
}

function showWelcomeError(message) {
  const el = $("welcomeError");
  el.textContent = message;
  el.classList.toggle("hidden", !message);
}
/* ---------- File operations ---------- */
async function loadFile(path, opts = {}) {
  if (!path) return;
  MGD("loadFile:", path, "keepSelection:", opts.keepSelection === true);
  refreshTauri();
  if (!mgIsTauri) {
    if (window.__TAURI__) {
      showWelcomeError("Tauri API недоступна (invoke не найден). Перезапустите приложение.");
      return;
    }
    return demo();
  }
  const keepSelection = opts.keepSelection === true;
  const prevSelected = new Set(state.selectedIds);
  const prevFocused = state._focusedId || null;
  setStatus("Загрузка…", "busy");
  try {
    const doc = await invoke("probe_document", { path });
    const tags = await invoke("load_tags", { path });
    state.doc = doc;
    state.tags = Array.isArray(tags) ? tags : [];
    state.path = doc.path || path;
    showWelcomeError("");

    if (keepSelection) {
      const existing = new Set(state.tags.map(tagId));
      state.selectedIds = new Set([...prevSelected].filter((id) => existing.has(id)));
      state._focusedId = existing.has(prevFocused) ? prevFocused : null;
    } else {
      // keep selection if ids still exist (common after save/reload)
      const existing = new Set(state.tags.map(tagId));
      state.selectedIds = new Set([...prevSelected].filter((id) => existing.has(id)));
      state._focusedId = existing.has(prevFocused) ? prevFocused : null;
    }

    // If group no longer exists, reset.
    if (state.group !== "all" && state.group !== "__privacy__") {
      const groups = new Set(state.tags.map((t) => t.key?.group).filter(Boolean));
      if (!groups.has(state.group)) state.group = "all";
    }

    render();
    setStatus("Готово", "ready");
  } catch (e) {
    const msg = String(e?.message || e);
    if (!state.doc) {
      showWelcomeError(msg);
      setStatus("Ошибка", "error");
    } else {
      showToast(msg, true);
      setStatus("Ошибка загрузки: " + msg, "error");
    }
  }
}

function resetViewState() {
  state.selectedIds = new Set();
  state._focusedId = null;
  state.group = "all";
  state.search = "";
  state.filter = { mode: "all", sensitiveOnly: false };
  state.view = "metadata";
  state.sort = { key: "tag", dir: "asc" };
  const search = $("search");
  if (search) search.value = "";
}

async function saveCopyAs() {
  MGD("saveCopyAs: старт");
  refreshTauri();
  if (!state.path) { showToast("Сначала откройте файл", true); return; }
  if (!mgIsTauri) { showToast("Сохранение копии доступно в desktop-приложении (Tauri).", true); return; }
  try {
    setStatus("Сохранение копии…", "busy");
    const saved = await invoke("save_copy_as", { sourcePath: state.path });
    if (!saved) { setStatus("Готово", "ready"); return; }
    showToast("Копия сохранена: " + saved, false);
    setStatus("Готово", "ready");
  } catch (e) {
    const msg = String(e?.message || e);
    showToast(msg, true);
    setStatus("Ошибка сохранения: " + msg, "error");
  }
}

async function openFile() {
  MGD("openFile: старт, mgIsTauri =", mgIsTauri, "| __TAURI__ =", !!window.__TAURI__);
  refreshTauri();
  if (!mgIsTauri) {
    if (window.__TAURI__) {
      MGD("openFile: __TAURI__ есть, но invoke не найден → ошибка");
      showWelcomeError("Tauri API недоступна (invoke не найден). Перезапустите приложение.");
      setStatus("Ошибка", "error");
      return;
    }
    MGD("openFile: Tauri нет → демо-режим");
    return demo();
  }
  try {
    showWelcomeError("");
    setStatus("Открытие файла…", "busy");
    const picked = await invoke("open_file_dialog");
    if (!picked) { setStatus("Готово", "ready"); return; }
    const canonical = await invoke("open_file_session", { path: picked });
    resetViewState();
    await loadFile(canonical);
  } catch (e) {
    const msg = String(e?.message || e);
    if (!state.doc) showWelcomeError(msg);
    else showToast(msg, true);
    setStatus("Ошибка открытия файла: " + msg, "error");
  }
}

function closeFile() {
  state.doc = null;
  state.tags = [];
  state.path = null;
  resetViewState();
  closeMenus();
  render();
  setStatus("Готово", "ready");
}
/* ---------- Render ---------- */
function render() {
  const hasDoc = !!state.doc;
  $("welcome").classList.toggle("hidden", hasDoc);
  $("workspace").classList.toggle("hidden", !hasDoc);
  if (!hasDoc) return;

  renderHeader();
  renderNav();
  renderView();
  renderInspector();
  renderStatus();
  syncMenus();
}

function renderHeader() {
  const doc = state.doc;
  $("fileName").textContent = doc.displayName || "—";
  $("fileName").title = doc.path || "";
  const parts = [];
  if (doc.format?.displayName) parts.push(doc.format.displayName);
  // Size and dimensions from tags if available
  const sizeTag = state.tags.find((t) => t.key?.name === "FileSize" || t.key?.name === "FileSizeBytes");
  const dimTag = state.tags.find((t) => t.key?.name === "ImageSize" || t.key?.name === "ImageDimensions");
  if (dimTag) parts.push(valueText(dimTag));
  if (sizeTag) {
    const raw = valueText(sizeTag);
    parts.push(formatSize(raw));
  }
  // don't duplicate path in secondary; show short path as hint only
  $("fileSecondary").textContent = parts.join(" · ") || shortPath(doc.path, 90);
  $("fileSecondary").title = doc.path || "";

  const canWrite = !!doc.capabilities?.canWriteTags;
  $("fileReadOnly").classList.toggle("hidden", canWrite);
  $("cleanBtn").disabled = !canWrite;
  $("addFieldBtn").disabled = !state.path;
}

function formatSize(raw) {
  const n = Number(String(raw).replace(/[^\d.]/g, ""));
  if (!Number.isFinite(n) || n <= 0) return String(raw);
  if (String(raw).includes("×") || String(raw).includes("x")) return String(raw);
  // If it's already human readable (contains letters) keep it
  if (/[a-zA-Zа-яА-Я]/.test(String(raw))) return String(raw);
  const units = ["Б", "КБ", "МБ", "ГБ"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  const num = i === 0 ? String(Math.round(v)) : v.toFixed(v >= 10 ? 1 : 2).replace(/\.0+$/, "").replace(/(\.\d*[1-9])0+$/, "$1");
  return `${num} ${units[i]}`;
}

function renderNav() {
  const groups = new Map();
  for (const t of state.tags) {
    const g = t.key?.group || "Other";
    groups.set(g, (groups.get(g) || 0) + 1);
  }
  // Stable order: known groups first in preferred order, then others alphabetically
  const preferred = ["EXIF", "XMP", "IPTC", "GPS", "Composite", "File", "AUDIO", "Office.Core", "Office.App", "Office.Custom", "PDF", "PDF.Info"];
  const keys = [...groups.keys()].sort((a, b) => {
    const ia = preferred.indexOf(a);
    const ib = preferred.indexOf(b);
    if (ia !== -1 || ib !== -1) return (ia === -1 ? 999 : ia) - (ib === -1 ? 999 : ib);
    return a.localeCompare(b, "ru");
  });

  $("navCountAll").textContent = String(state.tags.length);
  const sensitiveCount = state.tags.filter(isSensitive).length;
  $("navCountPrivacy").textContent = String(sensitiveCount);

  const container = $("groupNav");
  container.replaceChildren();
  for (const g of keys) {
    const btn = document.createElement("button");
    btn.className = "nav-item" + (state.group === g && state.view === "metadata" ? " active" : "");
    btn.dataset.nav = g;
    btn.innerHTML = `<span class="nav-label"></span><span class="nav-count">${groups.get(g)}</span>`;
    btn.querySelector(".nav-label").textContent = groupLabel(g);
    btn.title = g !== groupLabel(g) ? g : "";
    btn.addEventListener("click", () => {
      state.view = "metadata";
      state.group = g;
      closeNavOverlayIfNeeded();
      render();
    });
    container.append(btn);
  }

  // active states
  document.querySelectorAll(".nav-item[data-nav]").forEach((el) => {
    const nav = el.dataset.nav;
    const active = (nav === "__privacy__" && state.view === "privacy") ||
                   (nav === "all" && state.view === "metadata" && state.group === "all") ||
                   (nav !== "__privacy__" && nav !== "all" && state.view === "metadata" && state.group === nav);
    el.classList.toggle("active", active);
  });
}

function renderView() {
  const isPrivacy = state.view === "privacy";
  $("metadataView").classList.toggle("hidden", isPrivacy);
  $("privacyView").classList.toggle("hidden", !isPrivacy);
  if (isPrivacy) renderPrivacy();
  else renderTable();
}
function renderTable() {
  const rowsEl = $("rows");
  rowsEl.replaceChildren();
  const items = visibleTags();
  state._visibleTags = items;

  // keep selection/focus valid
  const visibleIds = new Set(items.map(tagId));
  if (state._focusedId && !visibleIds.has(state._focusedId)) {
    // keep focus id if tag still exists in full set; otherwise clear
    const stillExists = state.tags.some((t) => tagId(t) === state._focusedId);
    if (!stillExists) state._focusedId = null;
  }

  // empty state
  const hasAny = state.tags.length > 0;
  const empty = items.length === 0;
  $("emptyState").classList.toggle("hidden", !empty);
  $("metaTable").classList.toggle("hidden", empty);
  if (empty) {
    if (!hasAny) {
      $("emptyTitle").textContent = "Метаданные не найдены";
      $("emptyText").textContent = "В этом файле не найдено поддерживаемых метаданных.";
      $("emptyClearBtn").classList.add("hidden");
    } else {
      $("emptyTitle").textContent = "Нет подходящих тегов";
      $("emptyText").textContent = "Попробуйте изменить поиск, фильтр или выбранную группу.";
      $("emptyClearBtn").classList.toggle("hidden", !hasActiveFilters());
    }
  }

  // update sort indicators
  document.querySelectorAll(".th-btn[data-sort]").forEach((btn) => {
    const key = btn.dataset.sort;
    const ind = btn.querySelector(".sort-ind");
    const active = state.sort.key === key;
    btn.closest("th")?.setAttribute("aria-sort", active ? (state.sort.dir === "asc" ? "ascending" : "descending") : "none");
    ind.textContent = active ? (state.sort.dir === "asc" ? "▲" : "▼") : "";
  });

  // search clear visibility
  $("searchClear").classList.toggle("hidden", !state.search);
  renderFilterIndicator();

  items.forEach((tag, index) => {
    const id = tagId(tag);
    const tr = document.createElement("tr");
    tr.dataset.id = id;
    tr.dataset.index = String(index);
    tr.className = (state.selectedIds.has(id) ? "selected" : "") + (state._focusedId === id ? " focused-row" : "");
    tr.tabIndex = state._focusedId === id ? 0 : -1;
    tr.addEventListener("click", (e) => onRowClick(e, tag, index));
    tr.addEventListener("contextmenu", (e) => onRowContextMenu(e, tag, index));
    tr.addEventListener("keydown", (e) => onRowKeydown(e, tag, index));
    tr.addEventListener("focus", () => { state._focusedId = id; });

    // marker
    const tdMarker = document.createElement("td");
    tdMarker.className = "col-marker";
    if (isSensitive(tag)) {
      tdMarker.innerHTML = `<span class="marker" title="Потенциально чувствительный тег" aria-label="Чувствительный">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M12 2 4 5.5V11c0 5.25 3.4 9.15 8 10.5 4.6-1.35 8-5.25 8-10.5V5.5L12 2z"/></svg>
      </span>`;
    } else {
      tdMarker.innerHTML = `<span class="marker" aria-hidden="true"></span>`;
    }

    // tag name
    const tdTag = document.createElement("td");
    tdTag.className = "col-tag";
    const nameWrap = document.createElement("div");
    const nameEl = document.createElement("span");
    nameEl.className = "cell-tag-name";
    nameEl.textContent = tag.key?.name || tag.displayName || "(без имени)";
    nameEl.title = tag.key?.name || "";
    nameWrap.appendChild(nameEl);
    // show friendly display name only if meaningfully different
    const friendly = (tag.displayName || "").trim();
    const technical = (tag.key?.name || "").trim();
    if (friendly && friendly.toLowerCase() !== technical.toLowerCase()) {
      const friendlyEl = document.createElement("span");
      friendlyEl.className = "cell-tag-friendly";
      friendlyEl.textContent = friendly;
      nameWrap.appendChild(friendlyEl);
    }
    tdTag.appendChild(nameWrap);

    // value
    const tdVal = document.createElement("td");
    tdVal.className = "col-value";
    const val = valueText(tag);
    const mono = isTechnicalValue(tag);
    if (tag.writable && !isBinaryTag(tag)) {
      const input = document.createElement("input");
      input.type = "text";
      input.className = "inline-edit" + (mono ? " mono" : "");
      input.value = val;
      input.dataset.original = val;
      input.dataset.tagId = id;
      input.title = val;
      input.setAttribute("aria-label", `Значение: ${tag.key?.name || ""}`);
      input.placeholder = "(пусто)";
      input.addEventListener("focus", () => {
        selectSingle(tag, index, { focusRow: false });
      });
      input.addEventListener("change", () => {
        if (input.value === input.dataset.original) return;
        commitTagEdit(tag, input.value, input);
      });
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") { e.preventDefault(); input.blur(); }
        else if (e.key === "Escape") { e.preventDefault(); input.value = input.dataset.original; input.blur(); }
      });
      tdVal.appendChild(input);
    } else {
      const span = document.createElement("span");
      span.className = "cell-value" + (mono ? " mono" : "") + (!val ? " is-empty" : "");
      span.textContent = val || (isBinaryTag(tag) ? valueText(tag) : "(пусто)");
      span.title = val;
      tdVal.appendChild(span);
    }

    // group
    const tdGroup = document.createElement("td");
    tdGroup.className = "col-group cell-group";
    tdGroup.textContent = groupLabel(tag.key?.group);
    tdGroup.title = tag.key?.group || "";

    // access / actions
    const tdAccess = document.createElement("td");
    tdAccess.className = "col-access";
    if (!tag.writable) {
      tdAccess.innerHTML = `<span class="lock-icon" title="Только чтение" aria-label="Только чтение">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><rect x="5" y="10" width="14" height="10" rx="2"/><path d="M8 10V7a4 4 0 1 1 8 0v3"/></svg>
      </span>`;
    } else {
      // subtle affordance via row hover actions, not permanent buttons
      tdAccess.innerHTML = `<span class="muted" aria-hidden="true"></span>`;
    }

    tr.append(tdMarker, tdTag, tdVal, tdGroup, tdAccess);
    rowsEl.appendChild(tr);
  });
}
function isBinaryTag(tag) {
  return tag?.value?.kind === "binary";
}

function hasActiveFilters() {
  return !!state.search.trim() || state.filter.mode !== "all" || state.filter.sensitiveOnly || (state.group !== "all" && state.view === "metadata");
}

function renderFilterIndicator() {
  const parts = [];
  if (state.filter.mode === "writable") parts.push("редактируемые");
  if (state.filter.mode === "readonly") parts.push("только чтение");
  if (state.filter.sensitiveOnly) parts.push("чувствительные");
  const el = $("filterIndicator");
  el.textContent = parts.length ? `Фильтр: ${parts.join(", ")}` : "";
  el.classList.toggle("hidden", parts.length === 0);

  // sync menu checks
  $("filterAll").textContent = state.filter.mode === "all" ? "●" : "";
  $("filterWritable").textContent = state.filter.mode === "writable" ? "●" : "";
  $("filterReadonly").textContent = state.filter.mode === "readonly" ? "●" : "";
  $("filterSensitive").textContent = state.filter.sensitiveOnly ? "✓" : "";
  $("filterAll").parentElement?.setAttribute("aria-checked", String(state.filter.mode === "all"));
  $("filterWritable").parentElement?.setAttribute("aria-checked", String(state.filter.mode === "writable"));
  $("filterReadonly").parentElement?.setAttribute("aria-checked", String(state.filter.mode === "readonly"));
  $("filterSensitive").parentElement?.setAttribute("aria-checked", String(state.filter.sensitiveOnly));
}

function selectSingle(tag, index, opts = {}) {
  const id = tagId(tag);
  state.selectedIds = new Set([id]);
  state._focusedId = id;
  state.lastSelectedIndex = index;
  syncRowSelection();
  renderInspector();
  renderStatus();
  if (opts.focusRow) focusRowById(id);
}

function toggleSelection(tag, index) {
  const id = tagId(tag);
  const next = new Set(state.selectedIds);
  if (next.has(id)) next.delete(id); else next.add(id);
  state.selectedIds = next;
  state._focusedId = id;
  state.lastSelectedIndex = index;
  syncRowSelection();
  renderInspector();
  renderStatus();
}

function rangeSelect(index) {
  const items = state._visibleTags || visibleTags();
  if (!items.length) return;
  const anchor = state.lastSelectedIndex >= 0 ? state.lastSelectedIndex : index;
  const [from, to] = anchor <= index ? [anchor, index] : [index, anchor];
  const next = new Set(state.selectedIds);
  for (let i = from; i <= to; i++) next.add(tagId(items[i]));
  state.selectedIds = next;
  state._focusedId = tagId(items[index]);
  syncRowSelection();
  renderInspector();
  renderStatus();
}

function syncRowSelection() {
  document.querySelectorAll("#rows tr").forEach((tr) => {
    const id = tr.dataset.id;
    tr.classList.toggle("selected", state.selectedIds.has(id));
    tr.classList.toggle("focused-row", state._focusedId === id);
    tr.tabIndex = state._focusedId === id ? 0 : -1;
  });
}

function focusRowById(id) {
  const row = document.querySelector(`#rows tr[data-id="${CSS.escape(id)}"]`);
  if (row) row.focus();
}

function onRowClick(e, tag, index) {
  if (e.target.closest("input, button, a, textarea, select")) return;
  if (e.shiftKey) { rangeSelect(index); focusRowById(tagId(tag)); }
  else if (e.ctrlKey || e.metaKey) { toggleSelection(tag, index); focusRowById(tagId(tag)); }
  else { selectSingle(tag, index, { focusRow: false }); state._focusedId = tagId(tag); focusRowById(tagId(tag)); }
}

function onRowContextMenu(e, tag, index) {
  // If right-clicked row is not in selection, select it.
  const id = tagId(tag);
  if (!state.selectedIds.has(id)) {
    selectSingle(tag, index, { focusRow: false });
  }
  // Use native context menu? We don't have custom context menu UI built.
  // For P0 keep it simple: select row and let inspector show actions.
  // Preventing default would require a custom menu; we didn't build one.
}

function onRowKeydown(e, tag, index) {
  const items = state._visibleTags || visibleTags();
  if (e.key === "ArrowDown") {
    e.preventDefault();
    const next = Math.min(items.length - 1, index + 1);
    moveFocusToIndex(items, next, e.shiftKey);
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    const next = Math.max(0, index - 1);
    moveFocusToIndex(items, next, e.shiftKey);
  } else if (e.key === "Home") {
    e.preventDefault(); moveFocusToIndex(items, 0, e.shiftKey);
  } else if (e.key === "End") {
    e.preventDefault(); moveFocusToIndex(items, items.length - 1, e.shiftKey);
  } else if (e.key === "Enter" || e.key === "F2") {
    if (tag.writable && !isBinaryTag(tag)) {
      e.preventDefault();
      const row = document.querySelector(`#rows tr[data-id="${CSS.escape(tagId(tag))}"]`);
      const input = row?.querySelector("input.inline-edit");
      if (input) { input.focus(); input.select(); }
    }
  } else if (e.key === "Delete") {
    if (tag.writable) { e.preventDefault(); deleteTagWithConfirm(tag); }
  } else if (e.key === "Escape") {
    // clear selection? no; let global handler do.
  } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") {
    // let browser handle if inside input; otherwise copy value
    const active = document.activeElement;
    if (active && (active.tagName === "INPUT" || active.tagName === "TEXTAREA")) return;
    e.preventDefault();
    copyToClipboard(valueText(tag), "Значение скопировано");
  }
}

function moveFocusToIndex(items, index, extend) {
  if (!items[index]) return;
  const tag = items[index];
  if (extend) {
    rangeSelect(index);
  } else {
    selectSingle(tag, index, { focusRow: false });
  }
  state._focusedId = tagId(tag);
  syncRowSelection();
  focusRowById(tagId(tag));
}
/* ---------- Inspector ---------- */
function renderInspector() {
  const body = $("inspectorBody");
  const sel = selectedTags();

  if (!state.doc) {
    body.innerHTML = `<div class="inspector-empty"><p class="inspector-empty-text">Файл не открыт.</p></div>`;
    return;
  }

  if (sel.length === 0) {
    body.innerHTML = renderFileInspector();
    return;
  }
  if (sel.length > 1) {
    body.innerHTML = renderMultiInspector(sel);
    bindInspectorActions(sel);
    return;
  }
  body.innerHTML = renderSingleInspector(sel[0]);
  bindInspectorActions(sel);
}

function renderFileInspector() {
  const doc = state.doc;
  const rows = [];
  if (doc.displayName) rows.push(["Имя", esc(doc.displayName), false]);
  if (doc.format?.displayName) rows.push(["Формат", esc(doc.format.displayName), false]);
  const sizeTag = state.tags.find((t) => t.key?.name === "FileSize" || t.key?.name === "FileSizeBytes");
  const dimTag = state.tags.find((t) => t.key?.name === "ImageSize" || t.key?.name === "ImageDimensions");
  if (dimTag) rows.push(["Размер изображения", esc(valueText(dimTag)), true]);
  if (sizeTag) rows.push(["Размер файла", esc(formatSize(valueText(sizeTag))), false]);
  if (doc.path) rows.push(["Путь", esc(doc.path), true]);

  return `
    <div class="inspector-section">
      <p class="inspector-label">Файл</p>
      <p class="inspector-tag-name" style="font-family:var(--font-ui); font-size:15px;">${esc(doc.displayName || "—")}</p>
      <p class="inspector-tag-group">${esc(doc.format?.displayName || "")}</p>
    </div>
    <div class="inspector-section">
      <p class="inspector-label">Свойства</p>
      <div class="inspector-props">
        ${rows.map(([k,v,mono]) => `
          <div class="inspector-prop-name">${k}</div>
          <div class="inspector-prop-val ${mono ? "mono" : ""}">${v}</div>
        `).join("")}
      </div>
    </div>
    <div class="inspector-section">
      <p class="inspector-empty-text">Выберите тег в таблице, чтобы увидеть детали и действия.</p>
    </div>
  `;
}

function renderSingleInspector(tag) {
  const val = valueText(tag);
  const sensitive = isSensitive(tag);
  const riskLabels = {
    location: "Геолокация",
    personal: "Личные данные",
    timeline: "Дата и время",
  };
  const risks = (tag.risk || []).map((r) => riskLabels[r] || r);
  const typeLabel = ({ text:"Текст", integer:"Целое число", float:"Число", bool:"Логическое", dateTime:"Дата/время", list:"Список", binary:"Бинарные данные", unknown:"Неизвестно" })[tag.value?.kind] || "—";
  const access = tag.writable ? "Редактируемый" : "Только чтение";
  const canRemove = !!tag.writable; // backend supports delete for writable tags via apply_changes
  const desc = (tag.description || "").trim();
  const friendly = (tag.displayName || "").trim();
  const technical = (tag.key?.name || "").trim();
  const showFriendly = friendly && friendly.toLowerCase() !== technical.toLowerCase();

  let privacyNote = "";
  if (sensitive) {
    const reason = risks.length
      ? `Этот тег содержит ${risks.join(", ").toLowerCase()} и может раскрывать информацию о файле или его владельце.`
      : "Этот тег может содержать чувствительную информацию.";
    privacyNote = `
      <div class="inspector-section">
        <div class="inspector-note">
          <div class="inspector-note-title">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M12 2 4 5.5V11c0 5.25 3.4 9.15 8 10.5 4.6-1.35 8-5.25 8-10.5V5.5L12 2z"/></svg>
            <span>Чувствительные данные</span>
          </div>
          <div>${esc(reason)}</div>
        </div>
      </div>`;
  }

  return `
    <div class="inspector-section">
      <p class="inspector-label">Тег</p>
      <p class="inspector-tag-name">${esc(technical || "(без имени)")}</p>
      <p class="inspector-tag-group">${esc(groupLabel(tag.key?.group))}${tag.key?.group && tag.key.group !== groupLabel(tag.key.group) ? ` · <span class="mono">${esc(tag.key.group)}</span>` : ""}</p>
      ${showFriendly ? `<p class="inspector-tag-group" style="margin-top:4px;">${esc(friendly)}</p>` : ""}
    </div>

    <div class="inspector-section">
      <p class="inspector-label">Значение</p>
      <div class="inspector-value ${isTechnicalValue(tag) ? "mono" : ""} ${!val ? "empty" : ""}">${val ? esc(val) : "(пусто)"}</div>
    </div>

    <div class="inspector-section">
      <p class="inspector-label">Свойства</p>
      <div class="inspector-props">
        <div class="inspector-prop-name">Тип</div>
        <div class="inspector-prop-val">${esc(typeLabel)}</div>
        <div class="inspector-prop-name">Доступ</div>
        <div class="inspector-prop-val">${esc(access)}</div>
        <div class="inspector-prop-name">Группа</div>
        <div class="inspector-prop-val mono">${esc(tag.key?.group || "—")}</div>
        ${desc ? `<div class="inspector-prop-name">Описание</div><div class="inspector-prop-val">${esc(desc)}</div>` : ""}
      </div>
    </div>

    ${privacyNote}

    <div class="inspector-section">
      <p class="inspector-label">Действия</p>
      <div class="inspector-actions">
        ${tag.writable && !isBinaryTag(tag) ? `<button class="btn btn-secondary btn-small" data-inspector-action="edit">Изменить</button>` : ""}
        <button class="btn btn-secondary btn-small" data-inspector-action="copy-value">Копировать значение</button>
        <button class="btn btn-secondary btn-small" data-inspector-action="copy-name">Копировать имя</button>
        ${canRemove ? `<button class="btn btn-secondary btn-small" data-inspector-action="rename">Переименовать</button>` : ""}
        ${canRemove ? `<button class="btn btn-secondary btn-small" data-inspector-action="delete" style="color:var(--text-danger);">Удалить тег</button>` : ""}
      </div>
      ${!tag.writable ? `<p class="modal-hint" style="margin-top:10px;">Этот тег доступен только для чтения и не может быть изменён или удалён.</p>` : ""}
    </div>
  `;
}

function renderMultiInspector(tags) {
  const writable = tags.filter((t) => t.writable);
  const readonly = tags.filter((t) => !t.writable);
  const sensitive = tags.filter(isSensitive);
  return `
    <div class="inspector-section">
      <p class="inspector-label">Выбрано</p>
      <p class="inspector-tag-name" style="font-family:var(--font-ui); font-size:15px;">${tags.length} тегов</p>
      <p class="inspector-tag-group">Несколько тегов выбрано</p>
    </div>
    <div class="inspector-section">
      <p class="inspector-label">Сводка</p>
      <div class="inspector-props">
        <div class="inspector-prop-name">Редактируемых</div>
        <div class="inspector-prop-val">${writable.length}</div>
        <div class="inspector-prop-name">Только чтение</div>
        <div class="inspector-prop-val">${readonly.length}</div>
        <div class="inspector-prop-name">Чувствительных</div>
        <div class="inspector-prop-val">${sensitive.length}</div>
      </div>
    </div>
    <div class="inspector-section">
      <p class="inspector-label">Действия</p>
      <div class="inspector-actions">
        <button class="btn btn-secondary btn-small" data-inspector-action="copy-values">Копировать значения</button>
        ${writable.length > 0 ? `<button class="btn btn-secondary btn-small" data-inspector-action="delete-selected" style="color:var(--text-danger);">Удалить выбранные…</button>` : ""}
      </div>
      ${readonly.length > 0 && writable.length > 0 ? `<p class="modal-hint" style="margin-top:10px;">Теги только для чтения будут пропущены при удалении.</p>` : ""}
      ${writable.length === 0 ? `<p class="modal-hint" style="margin-top:10px;">Все выбранные теги доступны только для чтения.</p>` : ""}
    </div>
  `;
}
function bindInspectorActions(tags) {
  const body = $("inspectorBody");
  body.querySelectorAll("[data-inspector-action]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const action = btn.dataset.inspectorAction;
      const tag = tags[0];
      if (action === "edit") {
        focusValueEditor(tag);
      } else if (action === "copy-value") {
        copyToClipboard(valueText(tag), "Значение скопировано");
      } else if (action === "copy-name") {
        copyToClipboard(tag.key?.name || "", "Имя тега скопировано");
      } else if (action === "delete") {
        await deleteTagWithConfirm(tag);
      } else if (action === "rename") {
        await renameTagPrompt(tag);
      } else if (action === "copy-values") {
        const text = tags.map((t) => `${t.key?.name || ""}\t${valueText(t)}`).join("\n");
        copyToClipboard(text, "Значения скопированы");
      } else if (action === "delete-selected") {
        await deleteSelectedTags();
      }
    });
  });
}

function focusValueEditor(tag) {
  const id = tagId(tag);
  // ensure row is visible (if in metadata view)
  if (state.view !== "metadata") {
    state.view = "metadata";
    // keep group as-is; but make sure tag is visible
    render();
  }
  const row = document.querySelector(`#rows tr[data-id="${CSS.escape(id)}"]`);
  const input = row?.querySelector("input.inline-edit:not(:disabled)");
  if (input) {
    input.focus();
    input.select();
  } else {
    showToast("Этот тег нельзя редактировать прямо в таблице", true);
  }
}

async function copyToClipboard(text, okMessage) {
  try {
    await navigator.clipboard.writeText(text ?? "");
    showToast(okMessage || "Скопировано");
  } catch {
    // fallback
    const ta = document.createElement("textarea");
    ta.value = text ?? "";
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand("copy"); showToast(okMessage || "Скопировано"); }
    catch { showToast("Не удалось скопировать", true); }
    finally { ta.remove(); }
  }
}
/* ---------- Mutations (P0: immediate writes, truthful labels) ---------- */
async function commitTagEdit(tag, newValue, inputEl) {
  if (!state.path || !mgIsTauri) {
    showToast("Демо-режим: изменение не сохранено", true);
    if (inputEl) inputEl.value = inputEl.dataset.original || "";
    return;
  }
  if (state.busy) return;
  state.busy = true;
  setStatus("Сохранение…", "busy");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [{ op: "set", engineRef: tag.engineRef, value: newValue }],
      backup: true,
    });
    // update original so blur doesn't re-trigger
    if (inputEl) inputEl.dataset.original = newValue;
    showToast("Изменение сохранено");
    await loadFile(state.path, { keepSelection: true });
  } catch (e) {
    const msg = String(e?.message || e);
    showToast(msg, true);
    setStatus("Ошибка сохранения", "error");
    // reload to show actual state
    await loadFile(state.path, { keepSelection: true });
  } finally {
    state.busy = false;
  }
}

async function deleteTagWithConfirm(tag) {
  if (!state.path) return;
  if (!tag.writable) { showToast("Этот тег доступен только для чтения", true); return; }
  const name = tag.key?.name || tag.displayName || "тег";
  const ok = await confirmDialog({
    title: "Удалить тег",
    text: `Удалить тег «${name}» из файла?`,
    hint: "Изменение будет записано на диск. Будет создана резервная копия.",
    okLabel: "Удалить",
    danger: true,
  });
  if (!ok) return;
  await runDelete([tag]);
}

async function deleteSelectedTags() {
  const sel = selectedTags().filter((t) => t.writable);
  if (sel.length === 0) { showToast("Нет выбранных тегов, доступных для удаления", true); return; }
  const names = sel.slice(0, 5).map((t) => t.key?.name || t.displayName).join(", ");
  const more = sel.length > 5 ? ` и ещё ${sel.length - 5}` : "";
  const ok = await confirmDialog({
    title: "Удалить выбранные теги",
    text: `Удалить ${sel.length} тег(ов): ${names}${more}?`,
    hint: "Изменения будут записаны на диск. Будет создана резервная копия. Теги только для чтения не затрагиваются.",
    okLabel: "Удалить",
    danger: true,
  });
  if (!ok) return;
  await runDelete(sel);
}

async function runDelete(tags) {
  if (!state.path || !mgIsTauri) { showToast("Демо-режим: удаление не выполнено", true); return; }
  if (state.busy) return;
  state.busy = true;
  setStatus("Удаление…", "busy");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: tags.map((t) => ({ op: "delete", engineRef: t.engineRef })),
      backup: true,
    });
    // clear selection of deleted tags
    const deleted = new Set(tags.map(tagId));
    state.selectedIds = new Set([...state.selectedIds].filter((id) => !deleted.has(id)));
    showToast(tags.length > 1 ? `Удалено тегов: ${tags.length}` : "Тег удалён");
    await loadFile(state.path, { keepSelection: true });
  } catch (e) {
    const msg = String(e?.message || e);
    showToast(msg, true);
    setStatus("Ошибка удаления", "error");
  } finally {
    state.busy = false;
  }
}
/* ---------- Add field modal ---------- */
function openAddModal() {
  MGD("openAddModal: старт");
  if (!state.path) return;
  $("addGroup").value = guessDefaultGroup();
  $("addName").value = "";
  $("addValue").value = "";
  $("addError").classList.add("hidden");
  $("addError").textContent = "";
  $("addModal").classList.remove("hidden");
  setTimeout(() => $("addName").focus(), 0);
}

function closeAddModal() {
  $("addModal").classList.add("hidden");
}

function guessDefaultGroup() {
  // Use selected tag's group, or current nav group, or a sensible default
  const sel = primarySelectedTag();
  if (sel?.key?.group) return sel.key.group;
  if (state.group && state.group !== "all" && state.group !== "__privacy__") return state.group;
  const docGroups = state.tags.map((t) => t.key?.group);
  if (docGroups.includes("EXIF")) return "EXIF";
  if (docGroups.includes("XMP")) return "XMP";
  return "EXIF";
}

async function submitAddField() {
  const group = $("addGroup").value.trim();
  const name = $("addName").value.trim();
  const value = $("addValue").value;
  const err = $("addError");
  err.classList.add("hidden");

  if (!group) { err.textContent = "Укажите группу."; err.classList.remove("hidden"); $("addGroup").focus(); return; }
  if (!name) { err.textContent = "Укажите имя тега."; err.classList.remove("hidden"); $("addName").focus(); return; }
  if (!state.path) return;
  if (!mgIsTauri) { showToast("Демо-режим: поле не добавлено", true); return; }
  if (state.busy) return;

  state.busy = true;
  $("addConfirmBtn").disabled = true;
  setStatus("Добавление поля…", "busy");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [{ op: "setCustom", group, name, value }],
      backup: true,
    });
    closeAddModal();
    showToast("Поле добавлено");
    await loadFile(state.path, { keepSelection: false });
  } catch (e) {
    err.textContent = String(e?.message || e);
    err.classList.remove("hidden");
    setStatus("Ошибка", "error");
  } finally {
    state.busy = false;
    $("addConfirmBtn").disabled = false;
  }
}

/* ---------- Cleanup modal ---------- */
function openCleanupModal() {
  MGD("openCleanupModal: старт, doc =", state.doc?.displayName);
  if (!state.doc) return;
  $("cleanupTarget").textContent = state.doc.path || state.doc.displayName || "";
  $("cleanupTarget").title = state.doc.path || "";
  $("cleanupBackupCheck").checked = true;
  $("cleanupNoBackupWarn").classList.add("hidden");
  $("cleanupResult").classList.add("hidden");
  $("cleanupResult").textContent = "";
  $("cleanupResult").className = "modal-result hidden";
  $("cleanupConfirmBtn").disabled = !state.doc.capabilities?.canWriteTags;
  $("cleanupModal").classList.remove("hidden");
}

function closeCleanupModal() {
  if (state.busy) return;
  $("cleanupModal").classList.add("hidden");
}

async function runCleanup() {
  if (!state.path || !state.doc) return;
  if (!mgIsTauri) { showToast("Демо-режим: очистка не выполнена", true); return; }
  if (state.busy) return;

  const backup = $("cleanupBackupCheck").checked;
  state.busy = true;
  $("cleanupConfirmBtn").disabled = true;
  $("cleanupCancelBtn").disabled = true;
  setStatus("Очистка метаданных…", "busy");
  $("cleanupResult").className = "modal-result hidden";
  $("cleanupResult").classList.add("hidden");

  try {
    const result = await invoke("apply_changes", {
      path: state.path,
      changes: [
        {
          op: "deleteAll",
          scope: {
            groups: [],
            preserve: [],
            preserveColorProfile: false,
            preserveOrientation: false,
          },
        },
      ],
      backup,
    });

    const box = $("cleanupResult");
    box.classList.remove("hidden");
    box.className = "modal-result ok";
    const lines = ["Метаданные очищены."];
    if (result?.backupPath) lines.push("Резервная копия: " + result.backupPath);
    if (Array.isArray(result?.warnings) && result.warnings.length) {
      lines.push("");
      lines.push("Предупреждения:");
      for (const w of result.warnings) lines.push("• " + w);
    }
    box.textContent = lines.join("\n");
    showToast("Метаданные очищены");
    setStatus("Метаданные очищены", "ready");
    await loadFile(state.path, { keepSelection: false });
  } catch (e) {
    const msg = String(e?.message || e);
    const box = $("cleanupResult");
    box.classList.remove("hidden");
    box.className = "modal-result err";
    box.textContent = "Не удалось очистить метаданные.\n" + msg;
    showToast(msg, true);
    setStatus("Ошибка очистки", "error");
  } finally {
    state.busy = false;
    $("cleanupConfirmBtn").disabled = !state.doc?.capabilities?.canWriteTags;
    $("cleanupCancelBtn").disabled = false;
  }
}
/* ---------- Privacy view ---------- */
function sensitiveCategories(tags) {
  const cats = [
    { key: "location", title: "Геолокация", desc: "Может указывать, где был создан файл.", items: [] },
    { key: "personal", title: "Личные данные", desc: "Может указывать на автора, владельца или устройство.", items: [] },
    { key: "timeline", title: "Даты и время", desc: "Может раскрывать, когда файл был создан или изменён.", items: [] },
    { key: "other", title: "Прочее", desc: "", items: [] },
  ];
  for (const t of tags) {
    const risk = t.risk || [];
    if (t.key?.group === "GPS" || risk.includes("location")) cats[0].items.push(t);
    else if (risk.includes("personal")) cats[1].items.push(t);
    else if (risk.includes("timeline")) cats[2].items.push(t);
    else cats[3].items.push(t);
  }
  return cats.filter((c) => c.items.length > 0);
}

function renderPrivacy() {
  const sensitive = state.tags.filter(isSensitive);
  const summary = $("privacySummary");
  if (sensitive.length === 0) {
    summary.textContent = "Потенциально чувствительные теги не обнаружены.";
  } else {
    summary.textContent = `Найдено потенциально чувствительных тегов: ${sensitive.length}.`;
  }

  $("privacySelectionInfo").textContent = sensitive.length
    ? `Обнаружено: ${sensitive.length}`
    : "";

  const body = $("privacyBody");
  body.replaceChildren();

  if (sensitive.length === 0) {
    const empty = document.createElement("div");
    empty.className = "privacy-empty";
    empty.innerHTML = `
      <p class="privacy-empty-title">Потенциально чувствительные теги не обнаружены</p>
      <p class="privacy-empty-text">Это не означает, что файл полностью анонимен. Содержимое файла и нераспознанные метаданные также могут содержать идентифицирующую информацию.</p>
    `;
    body.appendChild(empty);
    return;
  }

  for (const cat of sensitiveCategories(sensitive)) {
    const section = document.createElement("section");
    section.className = "privacy-group";

    const header = document.createElement("div");
    header.className = "privacy-group-header";
    const h = document.createElement("h3");
    h.className = "privacy-group-title";
    h.textContent = cat.title;
    const count = document.createElement("span");
    count.className = "privacy-group-count";
    count.textContent = String(cat.items.length);
    header.append(h, count);
    section.appendChild(header);

    if (cat.desc) {
      const desc = document.createElement("p");
      desc.className = "privacy-group-desc";
      desc.textContent = cat.desc;
      section.appendChild(desc);
    }

    for (const tag of cat.items) {
      const item = document.createElement("div");
      item.className = "privacy-item";

      const left = document.createElement("div");
      const name = document.createElement("div");
      name.className = "privacy-item-name";
      name.textContent = tag.key?.name || tag.displayName || "—";
      const meta = document.createElement("div");
      meta.className = "privacy-item-meta";
      meta.textContent = groupLabel(tag.key?.group);
      left.append(name, meta);

      const value = document.createElement("div");
      value.className = "privacy-item-value";
      value.textContent = valueText(tag) || "(пусто)";

      const badge = document.createElement("div");
      badge.className = "privacy-item-badge is-sensitive";
      badge.innerHTML = `
        <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M12 2 4 5.5V11c0 5.25 3.4 9.15 8 10.5 4.6-1.35 8-5.25 8-10.5V5.5L12 2z"/></svg>
        <span>${tag.writable ? "Можно удалить" : "Только чтение"}</span>
      `;

      item.append(left, value, badge);
      // clicking row selects tag in inspector context (without toggling anything destructive)
      item.style.cursor = "pointer";
      item.addEventListener("click", () => {
        state.selectedIds = new Set([tagId(tag)]);
        state._focusedId = tagId(tag);
        // switch to metadata context? No - spec says "Selecting a row opens context inspector without toggling its checkbox"
        // We show inspector on the right (or as overlay). Just render inspector.
        renderInspector();
        renderStatus();
        openInspectorIfNarrow();
      });

      section.appendChild(item);
    }

    body.appendChild(section);
  }
}
/* ---------- Confirm dialog ---------- */
function confirmDialog({ title, text, hint, okLabel = "ОК", cancelLabel = "Отмена", danger = false }) {
  return new Promise((resolve) => {
    $("confirmTitle").textContent = title || "Подтверждение";
    $("confirmText").textContent = text || "";
    $("confirmHint").textContent = hint || "";
    $("confirmHint").classList.toggle("hidden", !hint);
    const okBtn = $("confirmOkBtn");
    okBtn.textContent = okLabel;
    okBtn.className = "btn " + (danger ? "btn-danger" : "btn-primary");
    $("confirmCancelBtn").textContent = cancelLabel;

    const overlay = $("confirmModal");
    overlay.classList.remove("hidden");

    const cleanup = (result) => {
      overlay.classList.add("hidden");
      okBtn.removeEventListener("click", onOk);
      $("confirmCancelBtn").removeEventListener("click", onCancel);
      overlay.removeEventListener("click", onOverlay);
      document.removeEventListener("keydown", onKey);
      resolve(result);
    };
    const onOk = () => cleanup(true);
    const onCancel = () => cleanup(false);
    const onOverlay = (e) => { if (e.target === overlay) cleanup(false); };
    const onKey = (e) => {
      if (e.key === "Escape") { e.preventDefault(); cleanup(false); }
      if (e.key === "Enter" && document.activeElement === okBtn) { e.preventDefault(); cleanup(true); }
    };
    okBtn.addEventListener("click", onOk);
    $("confirmCancelBtn").addEventListener("click", onCancel);
    overlay.addEventListener("click", onOverlay);
    document.addEventListener("keydown", onKey);
    setTimeout(() => okBtn.focus(), 0);
  });
}

/* ---------- Rename (preserve existing capability) ---------- */
async function renameTagPrompt(tag) {
  if (!state.path || !tag?.writable) return;
  const current = tag.key?.name || "";
  const newName = window.prompt("Новое название поля:", current);
  if (!newName || newName === current) return;
  if (!mgIsTauri) { showToast("Демо-режим: переименование не выполнено", true); return; }
  if (state.busy) return;
  state.busy = true;
  setStatus("Переименование…", "busy");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [{ op: "rename", engineRef: tag.engineRef, newName }],
      backup: true,
    });
    showToast("Поле переименовано");
    await loadFile(state.path, { keepSelection: false });
  } catch (e) {
    showToast(String(e?.message || e), true);
    setStatus("Ошибка", "error");
  } finally {
    state.busy = false;
  }
}
/* ---------- Status ---------- */
function renderStatus() {
  const msg = $("statusMessage");
  msg.textContent = state.status.message || "Готово";
  msg.className = "status-message" + (state.status.kind === "error" ? " is-error" : "");

  const total = state.tags.length;
  const visible = (state._visibleTags || visibleTags()).length;
  const selCount = state.selectedIds.size;
  const parts = [];
  parts.push(`${visible} из ${total} тегов`);
  if (selCount > 0) parts.push(`выбрано: ${selCount}`);
  $("statusCounts").textContent = parts.join(" · ");

  if (!state.doc) {
    $("statusWrite").textContent = "";
  } else if (!state.doc.capabilities?.canWriteTags) {
    $("statusWrite").textContent = "Только чтение";
  } else {
    $("statusWrite").textContent = "Изменения записываются сразу";
  }
}
/* ---------- Menus ---------- */
function closeMenus() {
  $("overflowMenu").classList.add("hidden");
  $("overflowBtn").setAttribute("aria-expanded", "false");
  $("filterMenu").classList.add("hidden");
  $("filterBtn").setAttribute("aria-expanded", "false");
}

function toggleMenu(menuId, btnId) {
  const menu = $(menuId);
  const btn = $(btnId);
  const willOpen = menu.classList.contains("hidden");
  closeMenus();
  if (willOpen) {
    menu.classList.remove("hidden");
    btn.setAttribute("aria-expanded", "true");
  }
}

function syncMenus() {
  $("menuCheckNav").textContent = state.navOpen ? "✓" : "";
  $("menuCheckInspector").textContent = state.inspectorOpen ? "✓" : "";
  const t = state.theme;
  $("menuThemeSystem").textContent = t === "system" ? "●" : "";
  $("menuThemeLight").textContent = t === "light" ? "●" : "";
  $("menuThemeDark").textContent = t === "dark" ? "●" : "";
  $("overflowMenu").querySelector('[data-action="theme-system"]')?.setAttribute("aria-checked", String(t === "system"));
  $("overflowMenu").querySelector('[data-action="theme-light"]')?.setAttribute("aria-checked", String(t === "light"));
  $("overflowMenu").querySelector('[data-action="theme-dark"]')?.setAttribute("aria-checked", String(t === "dark"));
}

/* ---------- Theme ---------- */
function applyTheme(theme) {
  state.theme = theme;
  savePref("mg.theme", theme);
  document.documentElement.setAttribute("data-theme", theme);
  // Also set on .app for CSS selectors
  const app = $("app");
  app.setAttribute("data-theme", theme);
  syncMenus();
}

function toggleThemeQuick() {
  // simple cycle
  const next = state.theme === "light" ? "dark" : state.theme === "dark" ? "system" : "light";
  applyTheme(next);
}

/* ---------- Layout / panels ---------- */
function isNarrow() { return window.innerWidth <= 899; }
function isMedium() { return window.innerWidth <= 1199; }

function applyLayout() {
  const body = $("workspaceBody");
  body.classList.toggle("nav-collapsed", !state.navOpen && !isNarrow());
  body.classList.toggle("inspector-collapsed", !state.inspectorOpen && !isMedium());
  // overlay modes
  body.classList.toggle("nav-overlay-open", state.navOpen && isNarrow());
  body.classList.toggle("inspector-overlay-open", state.inspectorOpen && isMedium());
  syncMenus();
}

function toggleNav() {
  state.navOpen = !state.navOpen;
  applyLayout();
}
function toggleInspector() {
  state.inspectorOpen = !state.inspectorOpen;
  applyLayout();
}
function openInspectorIfNarrow() {
  if (isMedium() && !state.inspectorOpen) {
    state.inspectorOpen = true;
    applyLayout();
  }
}
function closeNavOverlayIfNeeded() {
  if (isNarrow()) { state.navOpen = false; applyLayout(); }
}
function resetLayout() {
  state.navOpen = !isNarrow();
  state.inspectorOpen = !isMedium();
  $("workspaceBody").style.gridTemplateColumns = "";
  document.documentElement.style.removeProperty("--nav-w");
  document.documentElement.style.removeProperty("--inspector-w");
  applyLayout();
  closeMenus();
}

function handleResize() {
  // On crossing breakpoints, ensure sane defaults
  if (isMedium() && state.inspectorOpen && !$("workspaceBody").classList.contains("inspector-overlay-open")) {
    // When entering medium, hide inspector by default unless user explicitly opened overlay
    // but don't fight the user too much; just apply layout
  }
  applyLayout();
}
/* ---------- Splitters ---------- */
function initSplitters() {
  document.querySelectorAll(".splitter").forEach((splitter) => {
    splitter.addEventListener("pointerdown", (e) => {
      if (isMedium() && splitter.dataset.splitter === "inspector") return;
      if (isNarrow() && splitter.dataset.splitter === "nav") return;
      e.preventDefault();
      const which = splitter.dataset.splitter;
      const startX = e.clientX;
      const root = document.documentElement;
      const startNav = parseInt(getComputedStyle(root).getPropertyValue("--nav-w"), 10) || 200;
      const startIns = parseInt(getComputedStyle(root).getPropertyValue("--inspector-w"), 10) || 300;
      splitter.setPointerCapture(e.pointerId);

      const onMove = (ev) => {
        const dx = ev.clientX - startX;
        if (which === "nav") {
          const next = Math.max(160, Math.min(320, startNav + dx));
          root.style.setProperty("--nav-w", next + "px");
        } else {
          const next = Math.max(240, Math.min(480, startIns - dx));
          root.style.setProperty("--inspector-w", next + "px");
        }
      };
      const onUp = () => {
        splitter.removeEventListener("pointermove", onMove);
        splitter.removeEventListener("pointerup", onUp);
      };
      splitter.addEventListener("pointermove", onMove);
      splitter.addEventListener("pointerup", onUp);
    });

    splitter.addEventListener("keydown", (e) => {
      const which = splitter.dataset.splitter;
      const root = document.documentElement;
      const prop = which === "nav" ? "--nav-w" : "--inspector-w";
      const cur = parseInt(getComputedStyle(root).getPropertyValue(prop), 10) || (which === "nav" ? 200 : 300);
      const step = e.shiftKey ? 20 : 8;
      let delta = 0;
      if (e.key === "ArrowLeft") delta = -step;
      if (e.key === "ArrowRight") delta = step;
      if (!delta) return;
      e.preventDefault();
      const sign = which === "nav" ? 1 : -1;
      const min = which === "nav" ? 160 : 240;
      const max = which === "nav" ? 320 : 480;
      const next = Math.max(min, Math.min(max, cur + delta * sign));
      root.style.setProperty(prop, next + "px");
    });
  });
}
/* ---------- Events / wiring ---------- */
function bindStatic() {
  $("openBtn").addEventListener("click", openFile);
  $("openAnotherBtn").addEventListener("click", openFile);
  const saveCopyBtn = document.getElementById("saveCopyBtn");
  if (saveCopyBtn) saveCopyBtn.addEventListener("click", saveCopyAs);
  $("cleanBtn").addEventListener("click", openCleanupModal);
  $("privacyCleanBtn").addEventListener("click", openCleanupModal);

  $("search").addEventListener("input", (e) => {
    state.search = e.target.value;
    renderTable();
    renderStatus();
  });
  $("searchClear").addEventListener("click", () => {
    state.search = "";
    $("search").value = "";
    renderTable();
    renderStatus();
    $("search").focus();
  });

  $("addFieldBtn").addEventListener("click", openAddModal);
  $("emptyClearBtn").addEventListener("click", () => {
    state.search = "";
    $("search").value = "";
    state.filter = { mode: "all", sensitiveOnly: false };
    state.group = "all";
    state.view = "metadata";
    render();
  });

  // Overflow menu
  $("overflowBtn").addEventListener("click", (e) => { e.stopPropagation(); toggleMenu("overflowMenu", "overflowBtn"); });
  $("overflowMenu").addEventListener("click", (e) => {
    const item = e.target.closest("[data-action]");
    if (!item) return;
    const action = item.dataset.action;
    switch (action) {
      case "toggle-nav": toggleNav(); break;
      case "toggle-inspector": toggleInspector(); break;
      case "reset-layout": resetLayout(); break;
      case "theme-system": applyTheme("system"); closeMenus(); break;
      case "theme-light": applyTheme("light"); closeMenus(); break;
      case "theme-dark": applyTheme("dark"); closeMenus(); break;
      case "close-file": closeFile(); closeMenus(); break;
    }
  });

  // Filter menu
  $("filterBtn").addEventListener("click", (e) => { e.stopPropagation(); toggleMenu("filterMenu", "filterBtn"); });
  $("filterMenu").addEventListener("click", (e) => {
    const item = e.target.closest("[data-filter]");
    if (!item) return;
    const f = item.dataset.filter;
    if (f === "all") state.filter.mode = "all";
    else if (f === "writable") state.filter.mode = "writable";
    else if (f === "readonly") state.filter.mode = "readonly";
    else if (f === "sensitive") state.filter.sensitiveOnly = !state.filter.sensitiveOnly;
    renderTable();
    renderStatus();
    // keep filter menu open for checkbox toggle? close for radio
    if (f === "sensitive") { /* keep open */ } else { closeMenus(); }
  });

  // Nav privacy
  $("navPrivacy").addEventListener("click", () => {
    state.view = "privacy";
    state.group = "__privacy__";
    closeNavOverlayIfNeeded();
    render();
  });
  // "All tags" nav
  document.querySelector('.nav-item[data-nav="all"]').addEventListener("click", () => {
    state.view = "metadata";
    state.group = "all";
    closeNavOverlayIfNeeded();
    render();
  });

  // Inspector close
  $("inspectorCloseBtn").addEventListener("click", () => {
    state.inspectorOpen = false;
    applyLayout();
  });

  // Cleanup modal
  $("cleanupCloseBtn").addEventListener("click", closeCleanupModal);
  $("cleanupCancelBtn").addEventListener("click", closeCleanupModal);
  $("cleanupConfirmBtn").addEventListener("click", runCleanup);
  $("cleanupModal").addEventListener("click", (e) => { if (e.target === $("cleanupModal")) closeCleanupModal(); });
  $("cleanupBackupCheck").addEventListener("change", (e) => {
    $("cleanupNoBackupWarn").classList.toggle("hidden", e.target.checked);
  });

  // Add modal
  $("addCloseBtn").addEventListener("click", closeAddModal);
  $("addCancelBtn").addEventListener("click", closeAddModal);
  $("addConfirmBtn").addEventListener("click", submitAddField);
  $("addModal").addEventListener("click", (e) => { if (e.target === $("addModal")) closeAddModal(); });
  $("addName").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); submitAddField(); } });

  // Privacy refresh
  $("privacyRefreshBtn").addEventListener("click", () => loadFile(state.path, { keepSelection: true }));

  // Global click to close menus / overlays
  document.addEventListener("click", (e) => {
    if (!e.target.closest(".menu-anchor")) closeMenus();

    if (isNarrow() && state.navOpen) {
      const inNav = e.target.closest("#navPanel");
      const inToggle = e.target.closest('[data-action="toggle-nav"]') || e.target.closest("#overflowBtn");
      if (!inNav && !inToggle) {
        state.navOpen = false;
        applyLayout();
      }
    }
    if (isMedium() && state.inspectorOpen) {
      const inInspector = e.target.closest("#inspectorPanel");
      const inToggle = e.target.closest('[data-action="toggle-inspector"]') || e.target.closest("#overflowBtn");
      const inRow = e.target.closest("#rows tr");
      const inPrivacyItem = e.target.closest(".privacy-item");
      if (!inInspector && !inToggle && !inRow && !inPrivacyItem) {
        state.inspectorOpen = false;
        applyLayout();
      }
    }
  });

  // Global keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    const mod = e.ctrlKey || e.metaKey;
    const tag = (document.activeElement?.tagName || "").toLowerCase();
    const inInput = tag === "input" || tag === "textarea" || tag === "select" || document.activeElement?.isContentEditable;

    if (mod && e.key.toLowerCase() === "o") {
      e.preventDefault();
      openFile();
      return;
    }
    if (mod && e.key.toLowerCase() === "f") {
      if (state.doc && state.view !== "privacy") {
        e.preventDefault();
        $("search").focus();
        $("search").select();
      }
      return;
    }
    if (e.key === "Escape") {
      if (!$("confirmModal").classList.contains("hidden")) return; // confirm handles itself
      if (!$("addModal").classList.contains("hidden")) { closeAddModal(); return; }
      if (!$("cleanupModal").classList.contains("hidden")) { closeCleanupModal(); return; }
      if (!$("overflowMenu").classList.contains("hidden") || !$("filterMenu").classList.contains("hidden")) { closeMenus(); return; }
      if (document.activeElement === $("search") && state.search) {
        state.search = ""; $("search").value = ""; renderTable(); renderStatus(); return;
      }
      if (state.search) {
        // don't steal from other contexts unnecessarily
      }
      return;
    }
  });

  // Table sort
  document.querySelectorAll(".th-btn[data-sort]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.dataset.sort;
      if (state.sort.key === key) state.sort.dir = state.sort.dir === "asc" ? "desc" : "asc";
      else { state.sort.key = key; state.sort.dir = "asc"; }
      renderTable();
    });
  });

  window.addEventListener("resize", handleResize);
}

/* ---------- Init ---------- */
function applyStandaloneMode() {
  // Legacy standalone windows: ?view=sensitive|cleanup|main
  if (requestedView === "sensitive") {
    state.view = "privacy";
    state.group = "__privacy__";
  } else if (requestedView === "cleanup") {
    // will open cleanup modal after file loads
    state._openCleanupOnLoad = true;
  } else {
    state.view = "metadata";
  }
}

async function init() {
  MGD("init: старт");
  try {
  refreshTauri();
  MGD("init: bindStatic…");
  bindStatic();
  initSplitters();
  applyTheme(state.theme);
  applyStandaloneMode();
  applyLayout();
  MGD("init: UI инициализирован, theme =", state.theme);

  // default panel state based on width
  if (isMedium()) {
    state.inspectorOpen = false;
  }
  if (isNarrow()) {
    state.navOpen = false;
    state.inspectorOpen = false;
  }
  applyLayout();

  if (mgIsTauri && typeof listen === "function") {
    try {
      await listen(EVENT_FILE_OPENED, (e) => { MGD("событие file-opened:", e.payload); loadFile(e.payload).catch(console.error); });
      await listen(EVENT_FILE_UPDATED, (e) => { MGD("событие file-updated:", e.payload); loadFile(e.payload).catch(console.error); });
      MGD("init: слушатели событий установлены");
    } catch (e) {
      console.warn("event listen failed", e);
      MGD("❌ init: listen не удалось:", String(e?.message || e));
    }
    try {
      const path = await invoke("get_current_file");
      MGD("init: get_current_file →", path);
      if (path) await loadFile(path);
    } catch {
      // no current file
    }
  } else {
    // Browser/demo mode
    MGD("init: mgIsTauri=false → демо-режим");
    demo();
  }

  // If opened as standalone cleanup view, open modal once doc is ready
  if (state._openCleanupOnLoad && state.doc) {
    openCleanupModal();
    state._openCleanupOnLoad = false;
  }

  render();
  MGD("init: завершён");
  } catch (e) {
    MGD("❌ init ОШИБКА:", String(e?.message || e), e?.stack ? String(e.stack).split("\n").slice(0, 4).join("\n") : "");
    console.error("MetaGuard init failed", e);
    try {
      const el = document.getElementById('welcomeError');
      if (el) { el.textContent = 'Ошибка инициализации: ' + String(e?.message || e); el.classList.remove('hidden'); }
    } catch {}
    try { render(); } catch {}
  }
}

function demo() {
  MGD("demo(): вход в демо-режим (браузер без Tauri)");
  resetViewState();
  state.doc = {
    displayName: "photo.jpg",
    path: "C:\\Photos\\photo.jpg",
    format: { id: "jpeg", displayName: "JPEG" },
    capabilities: { canRead: true, canWriteTags: true },
    fingerprint: {},
  };
  state.tags = [
    { id:"EXIF:Artist:0", key:{group:"EXIF", name:"Artist", index:0}, displayName:"Artist", description:"Author", value:{kind:"text", value:"Jane Doe"}, rawValue:"Jane Doe", writable:true, risk:["personal"], engineRef:"EXIF:Artist", conflicts:[] },
    { id:"EXIF:Make:0", key:{group:"EXIF", name:"Make", index:0}, displayName:"Make", description:"Camera manufacturer", value:{kind:"text", value:"Canon"}, rawValue:"Canon", writable:true, risk:[], engineRef:"EXIF:Make", conflicts:[] },
    { id:"GPS:GPSLatitude:0", key:{group:"GPS", name:"GPSLatitude", index:0}, displayName:"GPSLatitude", description:"", value:{kind:"text", value:"55.7558"}, rawValue:"55.7558", writable:true, risk:["location"], engineRef:"GPS:GPSLatitude", conflicts:[] },
    { id:"GPS:GPSLongitude:0", key:{group:"GPS", name:"GPSLongitude", index:0}, displayName:"GPSLongitude", description:"", value:{kind:"text", value:"37.6173"}, rawValue:"37.6173", writable:true, risk:["location"], engineRef:"GPS:GPSLongitude", conflicts:[] },
    { id:"XMP:CreateDate:0", key:{group:"XMP", name:"CreateDate", index:0}, displayName:"CreateDate", description:"", value:{kind:"text", value:"2026:12:14 10:22:31"}, rawValue:"2026:12:14 10:22:31", writable:true, risk:["timeline"], engineRef:"XMP:CreateDate", conflicts:[] },
    { id:"File:FileSize:0", key:{group:"File", name:"FileSize", index:0}, displayName:"FileSize", description:"", value:{kind:"integer", value:"2431744"}, rawValue:"2431744", writable:false, risk:[], engineRef:"File:FileSize", conflicts:[] },
    { id:"Composite:ImageSize:0", key:{group:"Composite", name:"ImageSize", index:0}, displayName:"ImageSize", description:"", value:{kind:"text", value:"6000x4000"}, rawValue:"6000x4000", writable:false, risk:[], engineRef:"Composite:ImageSize", conflicts:[] },
  ];
  state.path = state.doc.path;
  if (requestedView === "sensitive") { state.view = "privacy"; state.group = "__privacy__"; }
  if (requestedView === "cleanup") { state._openCleanupOnLoad = true; }
  render();
}

window.__MG_MAIN_OK = true;
MGD("main.js: код выполнен полностью, вызов init()");
init();
