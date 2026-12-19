// 跨窗口共享的状态文案与排序规则。
//
// 设置页、Agent Watch 和托盘背后的前端展示共用同一套语义，避免同一个状态在不同窗口里出现不同说法；
// 模块只把后端状态转成可展示文案，不持有可变状态，也不执行任何 IPC。

(function registerUiState(root) {
  const MUSIC_LABELS = Object.freeze({
    off: Object.freeze({ title: "音乐舞动", detail: "开启后会跟随电脑声音舞动", notice: false, tone: "muted" }),
    listening: Object.freeze({ title: "聆听音乐", detail: "等待系统声音", notice: true, tone: "active" }),
    reacting: Object.freeze({ title: "跟随音乐中", detail: "声音正在带动舞步", notice: true, tone: "active" }),
    silent: Object.freeze({ title: "等待音乐", detail: "目前没有听到系统声音", notice: true, tone: "muted" }),
    error: Object.freeze({ title: "音乐舞动启动失败", detail: "请确认系统音频正在播放，然后重试", notice: true, tone: "error" }),
    disabled: Object.freeze({ title: "音乐舞动已关闭", detail: "可以在设置中重新开启", notice: true, tone: "muted" }),
  });

  const AGENT_STATUS_LABELS = Object.freeze({
    waiting: "待处理",
    error: "失败",
    compacting: "整理上下文",
    done: "完成",
    working: "处理中",
    tool_running: "调用工具",
    idle: "",
  });

  function musicMode(status) {
    if (!status) {
      return { title: "音乐舞动", detail: "读取状态中…", notice: false, tone: "muted" };
    }
    if (status.enabled === false) return { ...MUSIC_LABELS.disabled };
    return { ...(MUSIC_LABELS[status.phase] || MUSIC_LABELS.off) };
  }

  function musicMenu(status) {
    if (!status || status.enabled === false) {
      return { label: "音乐舞动（设置中已关闭）", enabled: false, action: "none" };
    }
    if (status.phase === "error") {
      return { label: "重试音乐舞动", enabled: true, action: "start" };
    }
    if (["listening", "reacting", "silent"].includes(status.phase)) {
      return { label: "停止音乐舞动", enabled: true, action: "stop" };
    }
    return { label: "跟随音乐舞动", enabled: true, action: "start" };
  }

  function agentAttentionRank(session) {
    const status = String(session?.status || "").toLowerCase();
    if (status === "waiting" || status === "error") return 0;
    if (status === "working" || status === "tool_running" || status === "compacting") return 1;
    if (status === "done") return 2;
    return 3;
  }

  function sortAgentSessions(sessions) {
    return [...(sessions || [])].sort((left, right) => {
      const byAttention = agentAttentionRank(left) - agentAttentionRank(right);
      if (byAttention) return byAttention;
      return Number(left?.age_sec ?? 0) - Number(right?.age_sec ?? 0);
    });
  }

  function agentStatusLabel(status) {
    return AGENT_STATUS_LABELS[String(status || "").toLowerCase()] || "";
  }

  root.UiState = Object.freeze({
    musicMode,
    musicMenu,
    agentAttentionRank,
    sortAgentSessions,
    agentStatusLabel,
  });
})(window);
