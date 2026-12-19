(function () {
  const tauri = window.__TAURI__;
  const listen = tauri?.event?.listen;
  const invoke = tauri?.core?.invoke;

  const root = document.getElementById("notification");
  const iconEl = document.getElementById("notificationIcon");
  const titleEl = document.getElementById("notificationTitle");
  const bodyEl = document.getElementById("notificationBody");
  const actionsEl = document.getElementById("notificationActions");

  let current = null;
  let hideTimer = null;
  let clickTimer = null;
  const queue = [];

  function escapeText(value) {
    return String(value ?? "");
  }

  function setTone(tone) {
    root.classList.remove("tone-info", "tone-success", "tone-warning", "tone-danger");
    root.classList.add(`tone-${tone || "info"}`);
  }

  function setHidden(hidden) {
    root.classList.toggle("hidden", hidden);
    root.toggleAttribute("inert", hidden);
    root.setAttribute("aria-hidden", String(hidden));
  }

  function scheduleHide(ttlMs) {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => hide("timeout"), Math.max(1800, Number(ttlMs) || 6000));
  }

  function resizeWindow() {
    if (!invoke) return;
    const expanded = root.classList.contains("expanded");
    const measured = Math.ceil(Math.max(document.body.scrollHeight, root.scrollHeight, 75));
    const height = expanded ? Math.max(measured, 122) : 75;
    invoke("cmd_notification_resize", { height }).catch(() => {});
  }

  function iconForPayload(payload) {
    if (payload?.source === "reminder") return "reminder";
    if (payload?.tone === "success") return "done";
    if (payload?.tone === "danger") return "error";
    if (payload?.tone === "warning") return "permission";
    return "activity";
  }

  function showNow(payload) {
    current = payload || {};
    const iconName = iconForPayload(current);
    if (iconEl) {
      iconEl.innerHTML = window.AgentIcons?.render(iconName) || "";
      if (current.tone === "warning" || current.tone === "danger") {
        window.AgentIcons?.pulse(iconEl.firstElementChild);
      }
    }
    window.AgentIcons?.setText(titleEl, escapeText(current.title || "提醒"));
    window.AgentIcons?.setText(bodyEl, escapeText(current.body || ""));
    actionsEl.replaceChildren(...(current.actions || []).map(renderAction));
    setTone(current.tone);
    root.classList.toggle("expanded", Boolean(current.body) || (current.actions || []).length > 0);
    setHidden(false);
    resizeWindow();
    scheduleHide(current.ttl_ms);
    const shown = current;
    const id = notificationId(shown);
    if (id && invoke && window.requestAnimationFrame) {
      window.requestAnimationFrame(() => window.requestAnimationFrame(() => {
        if (shown === current && !root.classList.contains("hidden")) {
          invoke("cmd_notification_rendered", { id }).catch(() => {});
        }
      }));
    }
  }

  function notificationId(payload) {
    const id = payload && payload.id;
    return id == null ? "" : String(id);
  }

  function isDuplicateNotification(payload) {
    const id = notificationId(payload);
    if (!id) return false;
    if (notificationId(current) === id) return true;
    return queue.some((item) => notificationId(item) === id);
  }

  function show(payload) {
    if (isDuplicateNotification(payload)) return;
    if (queue.length || (current && !root.classList.contains("hidden"))) {
      queue.push(payload || {});
      return;
    }
    showNow(payload);
  }

  function renderAction(action) {
    const button = document.createElement("button");
    button.className = "notification-action";
    button.type = "button";
    button.dataset.action = action.id;
    button.textContent = action.label || action.id;
    return button;
  }

  async function hide() {
    clearTimeout(hideTimer);
    clearTimeout(clickTimer);
    setHidden(true);
    root.classList.remove("expanded");
    invoke?.("cmd_notification_resize", { height: 75 }).catch(() => {});
    current = null;
    setTimeout(() => {
      if (current) return;
      if (root.classList.contains("hidden")) {
        const activeElement = document.activeElement;
        if (activeElement?.blur && root.contains(activeElement)) {
          activeElement.blur();
        }
        actionsEl.replaceChildren();
      }
      if (queue.length) {
        showNow(queue.shift());
      } else if (invoke) {
        invoke("cmd_notification_hide").catch(() => {});
      }
    }, 180);
  }

  root.addEventListener("click", () => {
    if (!current || root.classList.contains("hidden")) return;
    clearTimeout(clickTimer);
    clickTimer = setTimeout(() => hide("dismiss"), 180);
  });

  root.addEventListener("dblclick", () => {
    if (!current || root.classList.contains("hidden")) return;
    clearTimeout(clickTimer);
    root.classList.add("expanded");
    resizeWindow();
    scheduleHide(Math.max(current.ttl_ms || 6000, 8000));
  });

  actionsEl.addEventListener("click", async (event) => {
    const button = event.target.closest("[data-action]");
    if (!button || !current || button.disabled || root.classList.contains("hidden") || root.hasAttribute("inert")) return;
    event.stopPropagation();

    const notification = current;
    const action = button.dataset.action;
    const actionDefinition = (notification.actions || []).find((item) => String(item.id) === action);
    const actionLabel = actionDefinition?.label || action;
    const buttons = [...actionsEl.querySelectorAll(".notification-action")];

    clearTimeout(hideTimer);
    clearTimeout(clickTimer);
    buttons.forEach((item) => {
      item.disabled = true;
      const definition = (notification.actions || []).find((entry) => String(entry.id) === item.dataset.action);
      item.textContent = definition?.label || item.dataset.action;
    });
    button.textContent = "处理中…";
    window.AgentIcons?.setText(bodyEl, escapeText(notification.body || ""));
    setTone(notification.tone);

    try {
      if (!invoke) throw new Error("Notification action is unavailable");
      await invoke("cmd_notification_action", {
        action,
        reminderId: notification.reminder_id || null,
      });
      if (current === notification) hide("action");
    } catch {
      if (current !== notification) return;
      clearTimeout(hideTimer);
      buttons.forEach((item) => {
        item.disabled = false;
      });
      button.textContent = "重试";
      setTone("danger");
      root.classList.add("expanded");
      window.AgentIcons?.setText(bodyEl, `${actionLabel}没有成功，请重试。`);
      resizeWindow();
    }
  });

  window.__notificationShow = show;

  if (listen) {
    listen("notification-show", (event) => show(event.payload)).catch(() => {});
  }
})();
