const $ = (id) => document.getElementById(id);
const tauri = window.__TAURI__;
const invoke = tauri?.core?.invoke;
const listen = tauri?.event?.listen;
const isTauri = typeof invoke === "function";

const params = new URLSearchParams(location.search);
const requestedView = params.get("view");
const view = ["main", "sensitive", "cleanup"].includes(requestedView) ? requestedView : "main";
const standalone = view !== "main";

const EVENT_FILE_OPENED = "metaguard-file-opened";
const EVENT_FILE_UPDATED = "metaguard-file-updated";

const PANEL_BY_VIEW = {
  main: "panelTags",
  sensitive: "panelSensitive",
  cleanup: "panelCleanup",
};

const state = {
  doc: null,
  tags: [],
  path: null,
  group: "all",
  search: "",
  panels: { panelTags: true, panelSensitive: true, panelCleanup: true },
};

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
};

function groupLabel(group) {
  return GROUP_LABELS[group] || group;
}

function valueText(tag) {
  const v = tag.value || {};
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
      return "";
  }
}

function shortPath(path, max = 80) {
  if (!path) return "";
  return path.length > max ? "…" + path.slice(path.length - max + 1) : path;
}

function showToast(message, isError = false) {
  const el = $("toast");
  el.textContent = message;
  el.className = "toast " + (isError ? "error" : "ok");
  clearTimeout(showToast.timer);
  showToast.timer = setTimeout(() => el.classList.add("hidden"), 4000);
}

function showError(message) {
  const el = $("welcomeError");
  if (!el) return;
  el.textContent = message;
  el.classList.remove("hidden");
}

/* ---------- загрузка и синхронизация ---------- */

async function loadFile(path) {
  if (!path) return;
  if (!isTauri) {
    demo();
    return;
  }
  try {
    const doc = await invoke("probe_document", { path });
    const tags = await invoke("load_tags", { path });
    state.doc = doc;
    state.tags = tags;
    state.path = doc.path;
    state.group = "all";
    render();
  } catch (e) {
    if (standalone) showToast(String(e), true);
    else showError(String(e));
  }
}

async function openFile() {
  if (!isTauri) return demo();
  try {
    const picked = await invoke("open_file_dialog");
    if (!picked) return;
    const canonical = await invoke("open_file_session", { path: picked });
    await loadFile(canonical);
  } catch (e) {
    showError(String(e));
  }
}

async function detach(viewName) {
  if (!isTauri) return showToast("Демо-режим: отдельные окна недоступны");
  try {
    await invoke("open_companion_window", { view: viewName });
  } catch (e) {
    showToast(String(e), true);
  }
}

/* ---------- управление панелями ---------- */

function applyPanelVisibility() {
  for (const [id, visible] of Object.entries(state.panels)) {
    $(id).classList.toggle("hidden", !visible);
  }
  document.querySelectorAll("#windowMenu input[data-panel]").forEach((box) => {
    box.checked = state.panels[box.dataset.panel];
  });
}

function togglePanel(id, visible) {
  state.panels[id] = visible;
  applyPanelVisibility();
}

function resetLayout() {
  for (const id of Object.keys(state.panels)) {
    const panel = $(id);
    panel.style.left = "";
    panel.style.top = "";
    panel.style.width = "";
    panel.style.height = "";
    state.panels[id] = true;
  }
  applyPanelVisibility();
  $("windowMenu").classList.add("hidden");
}

function enableDragging() {
  document.querySelectorAll(".panel-title[data-drag]").forEach((handle) => {
    handle.addEventListener("pointerdown", (e) => {
      if (standalone) return;
      if (e.target.closest("button")) return;
      const panel = $(handle.dataset.drag);
      const rect = panel.getBoundingClientRect();
      const desktop = $("desktop").getBoundingClientRect();
      const dx = e.clientX - rect.left;
      const dy = e.clientY - rect.top;
      panel.style.left = rect.left - desktop.left + "px";
      panel.style.top = rect.top - desktop.top + "px";
      handle.setPointerCapture(e.pointerId);

      const move = (ev) => {
        const maxX = desktop.width - 80;
        const maxY = desktop.height - 40;
        panel.style.left =
          Math.max(0, Math.min(maxX, ev.clientX - desktop.left - dx)) + "px";
        panel.style.top =
          Math.max(0, Math.min(maxY, ev.clientY - desktop.top - dy)) + "px";
      };
      const up = () => {
        handle.removeEventListener("pointermove", move);
        handle.removeEventListener("pointerup", up);
      };
      handle.addEventListener("pointermove", move);
      handle.addEventListener("pointerup", up);
    });
  });
}

/* ---------- отрисовка ---------- */

function render() {
  document.body.classList.toggle("standalone", standalone);
  if (standalone) {
    document.querySelectorAll(".panel").forEach((p) => p.classList.remove("is-active"));
    $(PANEL_BY_VIEW[view]).classList.add("is-active");
  }

  if (!state.doc) {
    $("welcome").classList.remove("hidden");
    $("workspace").classList.add("hidden");
    return;
  }

  $("welcome").classList.add("hidden");
  $("workspace").classList.remove("hidden");
  if (!standalone) applyPanelVisibility();

  renderHeader();
  renderRows();
  renderSensitive();
  renderCleanup();
}

function renderHeader() {
  $("fileName").textContent = state.doc.displayName;
  $("filePath").textContent = state.doc.path;
  $("formatBadge").textContent = state.doc.format.displayName;
  const c = state.doc.capabilities;
  $("capBadge").textContent = c.canWriteTags ? "Редактируемый" : "Только чтение";
  $("capBadge").className = "badge " + (c.canWriteTags ? "ok" : "readonly");
}

/* ---------- панель: список + редактирование ---------- */

function visibleTags() {
  const q = state.search.trim().toLowerCase();
  return state.tags.filter((t) => {
    if (state.group !== "all" && t.key.group !== state.group) return false;
    if (!q) return true;
    return (t.key.name + " " + t.displayName + " " + valueText(t))
      .toLowerCase()
      .includes(q);
  });
}

function renderRows() {
  const rows = $("rows");
  rows.replaceChildren();
  const tags = visibleTags();
  $("tagCount").textContent = `${tags.length} из ${state.tags.length}`;
  $("empty").classList.toggle("hidden", tags.length > 0);

  for (const tag of tags) {
    const tr = document.createElement("tr");

    const name = document.createElement("td");
    const n = document.createElement("div");
    n.className = "tag-name";
    n.textContent = tag.displayName || tag.key.name;
    const tech = document.createElement("div");
    tech.className = "tag-tech";
    tech.textContent = tag.key.name;
    name.append(n, tech);

    const val = document.createElement("td");
    val.className = "value";
    const input = document.createElement("input");
    input.type = "text";
    input.className = "inline-input";
    input.value = valueText(tag);
    input.dataset.original = input.value;
    input.setAttribute("aria-label", "Значение тега " + tag.key.name);
    input.disabled = !tag.writable;
    input.title = tag.writable ? "" : "Поле доступно только для чтения";
    input.addEventListener("change", () => {
      if (input.value === input.dataset.original) return;
      saveTag(tag, input.value);
    });
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        input.blur();
      } else if (e.key === "Escape") {
        input.value = input.dataset.original;
        input.blur();
      }
    });
    val.append(input);

    const grp = document.createElement("td");
    grp.className = "muted";
    grp.textContent = groupLabel(tag.key.group);

    const wr = document.createElement("td");
    const badge = document.createElement("span");
    badge.className = "badge " + (tag.writable ? "ok" : "");
    badge.textContent = tag.writable ? "да" : "нет";
    wr.append(badge);

    const actions = document.createElement("td");
    if (tag.writable) {
      const ren = document.createElement("button");
      ren.className = "row-btn";
      ren.textContent = "✎";
      ren.title = "Переименовать поле";
      ren.setAttribute("aria-label", "Переименовать " + tag.key.name);
      ren.onclick = () => renameTag(tag);
      const del = document.createElement("button");
      del.className = "row-btn del";
      del.textContent = "×";
      del.title = "Удалить тег";
      del.setAttribute("aria-label", "Удалить тег " + tag.key.name);
      del.onclick = () => deleteTag(tag);
      actions.append(ren, del);
    }

    tr.append(name, val, grp, wr, actions);
    rows.append(tr);
  }
}

async function saveTag(tag, value) {
  if (!state.path) return;
  if (!isTauri) return showToast("Демо-режим: изменение не применено");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [{ op: "set", engineRef: tag.engineRef, value }],
      backup: true,
    });
    showToast("Сохранено");
    await loadFile(state.path);
  } catch (e) {
    showToast(String(e), true);
    await loadFile(state.path);
  }
}

async function deleteTag(tag) {
  if (!state.path || !confirm(`Удалить тег ${tag.key.name}?`)) return;
  if (!isTauri) return showToast("Демо-режим: изменение не применено");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [{ op: "delete", engineRef: tag.engineRef }],
      backup: true,
    });
    showToast("Тег удалён");
    await loadFile(state.path);
  } catch (e) {
    showToast(String(e), true);
  }
}

async function addField() {
  if (!state.path) return;
  const group = prompt("Группа поля (Office.Custom / PDF.Info / EXIF / AUDIO)", "Office.Custom");
  if (!group) return;
  const name = prompt("Название нового поля");
  if (!name) return;
  const value = prompt("Значение поля", "");
  if (value === null) return;
  if (!isTauri) return showToast("Демо-режим: поле не добавлено");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [{ op: "setCustom", group, name, value }],
      backup: true,
    });
    showToast("Поле добавлено");
    await loadFile(state.path);
  } catch (e) {
    showToast(String(e), true);
  }
}

async function renameTag(tag) {
  if (!state.path) return;
  const newName = prompt("Новое название поля", tag.key.name);
  if (!newName || newName === tag.key.name) return;
  if (!isTauri) return showToast("Демо-режим: поле не переименовано");
  try {
    await invoke("apply_changes", {
      path: state.path,
      changes: [
        { op: "rename", engineRef: tag.engineRef, newName },
      ],
      backup: true,
    });
    showToast("Поле переименовано");
    await loadFile(state.path);
  } catch (e) {
    showToast(String(e), true);
  }
}

/* ---------- панель: чувствительные данные ---------- */

function sensitiveCategories(tags) {
  const cats = {
    location: { title: "Геолокация", items: [] },
    personal: { title: "Личные данные", items: [] },
    timeline: { title: "Время и даты", items: [] },
    other: { title: "Прочее", items: [] },
  };
  for (const t of tags) {
    const risk = t.risk || [];
    if (t.key.group === "GPS" || risk.includes("location")) cats.location.items.push(t);
    else if (risk.includes("personal")) cats.personal.items.push(t);
    else if (risk.includes("timeline")) cats.timeline.items.push(t);
    else cats.other.items.push(t);
  }
  return Object.values(cats).filter((c) => c.items.length);
}

function renderSensitive() {
  $("sensitiveFile").textContent = `${state.doc.displayName} — ${shortPath(state.doc.path)}`;
  const sensitive = state.tags.filter((t) => (t.risk || []).length);
  $("sensitiveSummary").textContent = sensitive.length
    ? `Найдено ${sensitive.length} тегов, которые могут раскрыть личность, местоположение или время.`
    : "Конфиденциальных тегов не найдено.";

  const box = $("sensitiveGroups");
  box.replaceChildren();
  for (const cat of sensitiveCategories(sensitive)) {
    const section = document.createElement("div");
    section.className = "sensitive-section";
    const title = document.createElement("h3");
    title.textContent = `${cat.title} (${cat.items.length})`;
    section.append(title);
    for (const t of cat.items) {
      const item = document.createElement("div");
      item.className = "sensitive-item";
      const head = document.createElement("div");
      head.className = "sensitive-head";
      head.textContent = t.displayName || t.key.name;
      const meta = document.createElement("div");
      meta.className = "sensitive-meta";
      meta.textContent = `${groupLabel(t.key.group)} · ${t.risk.join(", ")}`;
      const value = document.createElement("div");
      value.className = "sensitive-value";
      value.textContent = valueText(t);
      item.append(head, meta, value);
      section.append(item);
    }
    box.append(section);
  }
}

/* ---------- панель: очистка ---------- */

function renderCleanup() {
  const d = state.doc;
  $("cleanupFile").textContent = `${d.displayName} — ${shortPath(d.path)}`;
  $("clearAllBtn").disabled = !d.capabilities.canWriteTags;

  const warnings = [];
  if (!d.capabilities.canWriteTags) warnings.push("Формат доступен только для чтения.");
  if (d.format.id === "pdf") {
    warnings.push("В PDF старые версии данных могут остаться в файле.");
  }
  const box = $("cleanupWarnings");
  box.replaceChildren();
  for (const w of warnings) {
    const p = document.createElement("div");
    p.className = "warning";
    p.textContent = w;
    box.append(p);
  }

  const result = $("cleanupResult");
  result.classList.add("hidden");
  result.replaceChildren();
}

async function clearAll() {
  if (!state.path || !confirm("Удалить все метаданные файла? Будет создана резервная копия.")) {
    return;
  }
  if (!isTauri) {
    showToast("Демо-режим: очистка не применена");
    return;
  }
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
      backup: $("backupCheck").checked,
    });
    const box = $("cleanupResult");
    box.replaceChildren();
    const ok = document.createElement("div");
    ok.className = "result-ok";
    ok.textContent = "Метаданные очищены";
    box.append(ok);
    if (result.backupPath) {
      const b = document.createElement("div");
      b.className = "muted";
      b.textContent = "Резервная копия: " + result.backupPath;
      box.append(b);
    }
    for (const w of result.warnings || []) {
      const el = document.createElement("div");
      el.className = "warning";
      el.textContent = w;
      box.append(el);
    }
    box.classList.remove("hidden");
    showToast("Метаданные очищены");
    await loadFile(state.path);
  } catch (e) {
    showToast(String(e), true);
  }
}

/* ---------- демо-режим ---------- */

function demo() {
  state.doc = {
    displayName: "photo.jpg",
    path: "demo/photo.jpg",
    format: { id: "jpeg", displayName: "JPEG" },
    capabilities: { canRead: true, canWriteTags: true },
    fingerprint: {},
  };
  state.tags = [
    ["EXIF", "Artist", "Jane Doe", true, ["personal"]],
    ["EXIF", "Make", "Canon", true, []],
    ["GPS", "GPSLatitude", "55.7558", true, ["location"]],
    ["GPS", "GPSLongitude", "37.6173", true, ["location"]],
    ["XMP", "CreateDate", "2026:12:14 10:22:31", true, ["timeline"]],
    ["File", "FileSize", "2 431 744", false, []],
    ["Composite", "ImageSize", "6000x4000", false, []],
  ].map(([g, n, v, w, r]) => ({
    id: g + ":" + n,
    key: { group: g, name: n, index: 0 },
    displayName: n,
    description: null,
    value: { kind: "text", value: v },
    rawValue: v,
    writable: w,
    risk: r,
    engineRef: g + ":" + n,
    conflicts: [],
  }));
  state.path = state.doc.path;
  render();
}

/* ---------- инициализация ---------- */

function bindStatic() {
  $("openBtn").onclick = openFile;
  $("openAnotherBtn").onclick = openFile;
  $("closeBtn").onclick = () => {
    state.doc = null;
    state.tags = [];
    state.path = null;
    render();
  };
  $("search").oninput = (e) => {
    state.search = e.target.value;
    renderRows();
  };
  $("addFieldBtn").onclick = addField;
  $("sensitiveRefreshBtn").onclick = () => loadFile(state.path);
  $("clearAllBtn").onclick = clearAll;

  $("windowMenuBtn").onclick = (e) => {
    e.stopPropagation();
    $("windowMenu").classList.toggle("hidden");
    $("windowMenuBtn").classList.toggle("active");
  };
  document.addEventListener("click", (e) => {
    if (!e.target.closest(".menu")) {
      $("windowMenu").classList.add("hidden");
      $("windowMenuBtn").classList.remove("active");
    }
  });
  document.querySelectorAll("#windowMenu input[data-panel]").forEach((box) => {
    box.onchange = () => togglePanel(box.dataset.panel, box.checked);
  });
  $("resetLayoutBtn").onclick = resetLayout;
  document.querySelectorAll(".close-panel").forEach((btn) => {
    btn.onclick = () => togglePanel(btn.dataset.panel, false);
  });
  document.querySelectorAll(".detach").forEach((btn) => {
    btn.onclick = () => detach(btn.dataset.view);
  });

  enableDragging();
}

async function init() {
  bindStatic();
  if (isTauri && typeof listen === "function") {
    await listen(EVENT_FILE_OPENED, (e) => loadFile(e.payload));
    await listen(EVENT_FILE_UPDATED, (e) => loadFile(e.payload));
    if (standalone) {
      const path = await invoke("get_current_file");
      if (path) await loadFile(path);
    }
    render();
  } else {
    demo();
  }
}

init();
