const invoke = window.__TAURI__?.core?.invoke;
const listen = window.__TAURI__?.event?.listen;

const MAIN_VIEW_HEIGHT = 290;
const LOADING_VIEW_HEIGHT = MAIN_VIEW_HEIGHT;
const ERROR_VIEW_HEIGHT = 196;
const LIBRARY_COLUMNS = 2;
const LIBRARY_ROW_HEIGHT = 76;
const LIBRARY_GAP = 8;
const PANEL_CHROME_HEIGHT = 74;

const ACTION_COPY = {
  invasion: {
    description: "守住桌面，来一局快节奏防守",
    badge: "现在玩",
  },
  gamelib: {
    description: "看看有哪些小游戏",
    badge: "更多游戏",
  },
};

let actions = [];
let libraryActions = [];
let actionsLoaded = false;
let loadPromise = null;
let inLibraryView = false;
let selectedIndex = 0;
let viewState = "loading";
let busy = false;

function currentActions() {
  return inLibraryView ? libraryActions : actions;
}

function enabledIndexes(items = currentActions()) {
  return items.flatMap((action, index) => (action.enabled ? [index] : []));
}

function ensureSelection() {
  const enabled = enabledIndexes();
  if (!enabled.length) {
    selectedIndex = -1;
    return;
  }
  if (!enabled.includes(selectedIndex)) selectedIndex = enabled[0];
}

function setFeedback(kind, title, detail = "", retry = null) {
  const box = document.getElementById("panel-feedback");
  if (!box) return;
  box.replaceChildren();
  box.classList.remove("hidden", "error");
  box.setAttribute("role", kind === "error" ? "alert" : "status");

  const copy = document.createElement("div");
  copy.className = "feedback-copy";
  const heading = document.createElement("strong");
  heading.textContent = title;
  copy.appendChild(heading);
  if (detail) {
    const body = document.createElement("span");
    body.textContent = detail;
    copy.appendChild(body);
  }
  box.appendChild(copy);

  if (kind === "error") box.classList.add("error");
  if (retry) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "重试";
    button.addEventListener("click", retry);
    box.appendChild(button);
  }
  resizePanel();
}

function clearFeedback() {
  const box = document.getElementById("panel-feedback");
  if (!box) return;
  box.replaceChildren();
  box.classList.add("hidden");
  box.removeAttribute("role");
}

function viewportHeight() {
  if (viewState === "loading") return LOADING_VIEW_HEIGHT;
  if (viewState === "error") return ERROR_VIEW_HEIGHT;
  const base = inLibraryView
    ? PANEL_CHROME_HEIGHT +
      Math.ceil(libraryActions.length / LIBRARY_COLUMNS) * LIBRARY_ROW_HEIGHT +
      Math.max(0, Math.ceil(libraryActions.length / LIBRARY_COLUMNS) - 1) * LIBRARY_GAP
    : actions.length > 1 ? MAIN_VIEW_HEIGHT : 200;
  const feedback = document.getElementById("panel-feedback");
  const extra = feedback && !feedback.classList.contains("hidden")
    ? feedback.offsetHeight + 12
    : 0;
  return base + extra;
}

async function resizePanel() {
  if (!invoke) return;
  try {
    await invoke("cmd_resize_panel", { height: viewportHeight() });
  } catch {
    reportPanelLog("调整面板高度失败");
  }
}

function renderHeader() {
  const back = document.getElementById("panel-back");
  const title = document.getElementById("panel-title");
  const hint = document.getElementById("panel-hint");
  if (back) back.classList.toggle("hidden", !inLibraryView || viewState === "error");
  if (title) title.textContent = inLibraryView ? "游戏库" : "玩一会儿";
  // 左侧已有「返回」按钮，右侧只提示选择/打开，避免同一动作说两遍。
  if (hint) hint.textContent = inLibraryView ? "方向键选择 · A 打开" : "方向键选择 · A 确认";
}

function createCell(action, index) {
  const cell = document.createElement("button");
  const enabled = Boolean(action.enabled);
  const copy = ACTION_COPY[action.id] || {};
  cell.type = "button";
  cell.className = "cell";
  cell.dataset.index = String(index);
  cell.disabled = !enabled;
  cell.setAttribute("role", "option");
  cell.setAttribute("aria-selected", "false");
  cell.setAttribute("tabindex", "-1");
  if (!enabled) cell.title = "暂不可用";

  if (!inLibraryView && action.id === "invasion") cell.classList.add("primary");
  if (!inLibraryView && action.id === "gamelib") cell.classList.add("secondary");

  const icon = document.createElement("span");
  icon.className = "icon";
  icon.setAttribute("aria-hidden", "true");
  icon.textContent = action.icon || "•";
  cell.appendChild(icon);

  const text = document.createElement("span");
  text.className = "copy";
  const label = document.createElement("span");
  label.className = "label";
  label.textContent = action.label || action.id;
  text.appendChild(label);
  if (copy.description || action.id === "gamelib") {
    const description = document.createElement("span");
    description.className = "description";
    description.textContent = action.id === "gamelib"
      ? libraryActions.length
        ? `${libraryActions.length} 种小游戏，慢慢挑`
        : "看看有哪些小游戏"
      : copy.description;
    text.appendChild(description);
  }
  cell.appendChild(text);

  if (copy.badge) {
    const badge = document.createElement("span");
    badge.className = "badge";
    badge.textContent = copy.badge;
    cell.appendChild(badge);
  }

  cell.addEventListener("click", () => {
    if (!enabled || busy) return;
    selectedIndex = index;
    updateSelection();
    activateSelected();
  });
  cell.addEventListener("focus", () => {
    if (!enabled) return;
    selectedIndex = index;
    updateSelection();
  });
  return cell;
}

function render() {
  const grid = document.getElementById("grid");
  if (!grid) return;
  grid.replaceChildren();
  grid.classList.remove("main-view", "library-view", "loading-view", "hidden");
  renderHeader();

  if (viewState === "loading") {
    grid.classList.add("loading-view");
    grid.setAttribute("aria-busy", "true");
    for (let index = 0; index < 2; index += 1) {
      const skeleton = document.createElement("div");
      skeleton.className = "skeleton";
      skeleton.setAttribute("aria-hidden", "true");
      grid.appendChild(skeleton);
    }
    clearFeedback();
    resizePanel();
    return;
  }

  grid.removeAttribute("aria-busy");
  if (viewState === "error") {
    grid.classList.add("hidden");
    resizePanel();
    return;
  }

  const items = currentActions();
  if (!items.length) {
    showLoadError();
    return;
  }
  ensureSelection();
  grid.classList.add(inLibraryView ? "library-view" : "main-view");
  if (!inLibraryView && items.length === 1) grid.classList.add("single-main");
  items.forEach((action, index) => grid.appendChild(createCell(action, index)));
  updateSelection();
  clearFeedback();
  resizePanel();
}

function updateSelection(focus = false) {
  const cells = [...document.querySelectorAll(".cell")];
  cells.forEach((cell, index) => {
    const selected = index === selectedIndex && !cell.disabled;
    cell.classList.toggle("is-selected", selected);
    cell.setAttribute("aria-selected", String(selected));
    cell.tabIndex = selected ? 0 : -1;
  });
  if (focus && cells[selectedIndex] && !cells[selectedIndex].disabled) {
    cells[selectedIndex].focus({ preventScroll: true });
  }
}

function selectIndex(index, focus = true) {
  selectedIndex = index;
  updateSelection(focus);
}

function moveSelection(dx, dy) {
  if (viewState !== "ready" || busy) return;
  const items = currentActions();
  const enabled = enabledIndexes(items);
  if (!enabled.length) return;
  ensureSelection();

  const currentColumns = inLibraryView ? LIBRARY_COLUMNS : 1;
  const totalRows = Math.ceil(items.length / currentColumns);
  const x = selectedIndex % currentColumns;
  const y = Math.floor(selectedIndex / currentColumns);
  const screenDy = -dy;

  if (dx) {
    for (let nx = x + dx; nx >= 0 && nx < currentColumns; nx += dx) {
      const candidate = y * currentColumns + nx;
      if (items[candidate]?.enabled) return selectIndex(candidate);
    }
    const fallback = dx > 0 ? enabled[0] : enabled[enabled.length - 1];
    return selectIndex(fallback);
  }

  for (let ny = y + screenDy; ny >= 0 && ny < totalRows; ny += screenDy) {
    const offsets = [0];
    for (let distance = 1; distance < currentColumns; distance += 1) {
      offsets.push(distance, -distance);
    }
    for (const offset of offsets) {
      const nx = x + offset;
      if (nx < 0 || nx >= currentColumns) continue;
      const candidate = ny * currentColumns + nx;
      if (items[candidate]?.enabled) return selectIndex(candidate);
    }
  }
  const fallback = screenDy > 0 ? enabled[0] : enabled[enabled.length - 1];
  selectIndex(fallback);
}

function showLibrary() {
  if (viewState !== "ready") return;
  inLibraryView = true;
  selectedIndex = 0;
  render();
}

function backToMain() {
  if (!inLibraryView) return;
  inLibraryView = false;
  selectedIndex = 0;
  render();
}

async function activateSelected() {
  const action = currentActions()[selectedIndex];
  if (!action?.enabled || busy || viewState !== "ready") return;
  if (action.id === "gamelib") {
    showLibrary();
    return;
  }
  if (!invoke) {
    setFeedback("error", "现在不能打开游戏", "请回到 BitCat 窗口后再试。", activateSelected);
    return;
  }

  busy = true;
  const cell = document.querySelector(`.cell[data-index="${selectedIndex}"]`);
  cell?.classList.add("is-busy");
  cell?.setAttribute("aria-busy", "true");
  setFeedback("loading", "准备游戏…");
  try {
    await invoke("cmd_execute_panel_action", { id: action.id });
    clearFeedback();
  } catch {
    setFeedback("error", "没能打开这个游戏", "可以再试一次；如果仍然失败，请重新载入配置。", activateSelected);
  } finally {
    busy = false;
    cell?.classList.remove("is-busy");
    cell?.removeAttribute("aria-busy");
  }
}

async function closePanel() {
  if (inLibraryView && viewState === "ready") {
    backToMain();
    return;
  }
  if (!invoke) return;
  try {
    await invoke("cmd_hide_panel");
  } catch {
    setFeedback("error", "面板没有关闭", "请再试一次。", closePanel);
  }
}

function showLoadError() {
  viewState = "error";
  inLibraryView = false;
  selectedIndex = -1;
  setFeedback("error", "没能准备游戏面板", "请重试；如果仍然失败，请重新载入配置。", () => loadPanelActions(true));
  render();
}

document.addEventListener("keydown", async (event) => {
  if (event.key === "Escape") {
    event.preventDefault();
    await closePanel();
    return;
  }
  const target = event.target;
  if (target instanceof HTMLButtonElement && !target.classList.contains("cell")) return;

  switch (event.key) {
    case "ArrowUp":
      event.preventDefault();
      moveSelection(0, 1);
      break;
    case "ArrowDown":
      event.preventDefault();
      moveSelection(0, -1);
      break;
    case "ArrowLeft":
      event.preventDefault();
      moveSelection(-1, 0);
      break;
    case "ArrowRight":
      event.preventDefault();
      moveSelection(1, 0);
      break;
    case "Enter":
    case " ":
      event.preventDefault();
      await activateSelected();
      break;
  }
});

function reportPanelLog(message) {
  if (invoke) invoke("cmd_panel_log", { msg: message }).catch(() => {});
}

async function initEvents() {
  const events = window.__TAURI__?.event;
  if (!events?.listen) {
    reportPanelLog("事件连接不可用，手柄导航暂不可用");
    return;
  }
  try {
    await events.listen("panel-nav", (event) => {
      const payload = event.payload;
      const dx = Array.isArray(payload) ? payload[0] : payload.dx;
      const dy = Array.isArray(payload) ? payload[1] : payload.dy;
      moveSelection(dx | 0, dy | 0);
    });
    await events.listen("panel-confirm", () => activateSelected());
    await events.listen("panel-close", () => closePanel());
  } catch {
    reportPanelLog("手柄事件连接失败");
  }
}

async function loadPanelActions(force = false) {
  if (loadPromise) return loadPromise;
  if (actionsLoaded && !force) return;

  viewState = "loading";
  inLibraryView = false;
  selectedIndex = 0;
  render();
  if (!invoke) {
    actionsLoaded = false;
    showLoadError();
    return;
  }

  loadPromise = (async () => {
    try {
      const vm = await invoke("cmd_get_panel_actions");
      actions = Array.isArray(vm.actions) ? vm.actions : [];
      libraryActions = Array.isArray(vm.library) ? vm.library : [];
      actionsLoaded = true;
      viewState = "ready";
      render();
    } catch {
      actionsLoaded = false;
      showLoadError();
    } finally {
      loadPromise = null;
    }
  })();
  return loadPromise;
}

document.addEventListener("wheel", (event) => event.preventDefault(), { passive: false });
document.getElementById("panel-back")?.addEventListener("click", backToMain);

window.addEventListener("focus", () => loadPanelActions());
initEvents();
loadPanelActions();

if (typeof window !== "undefined") {
  window.__panelTest = {
    setActions: (main, library) => {
      actions = main;
      libraryActions = library;
      actionsLoaded = true;
      inLibraryView = false;
      selectedIndex = 0;
      viewState = "ready";
      render();
    },
    showLibrary,
    backToMain,
    currentActions: () => currentActions().map((action) => action.id),
    moveSelection,
    selectedIndex: () => selectedIndex,
    viewState: () => viewState,
    viewportHeight,
    closePanel,
  };
}
