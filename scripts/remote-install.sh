#!/usr/bin/env sh
# Install BitCat remote Agent Watch hooks on macOS/Linux.
# Claude Code/Codex: hook JSON is forwarded by sender.sh.
# pi/opencode: a cross-platform watcher extension/plugin is written directly.
# All of them send read-only events to the Windows monitor.
set -eu

MARKER="bitcat-remote-watch"
KNOWN_MARKERS="bitcat-remote-watch,bitcat-claude-code-watch,bitcat-codex-watch,ai-pad-remote-watch"
HOST=""
HOSTS=""
PORT="5342"
SOURCE="all"
UNINSTALL="0"
SELF_TEST="1"

usage() {
  cat <<'EOF'
Usage: remote-install.sh --host <windows-ip> [--hosts "ip1 ip2"] [--port 5342] [--source claude_code|codex|pi|opencode|all] [--no-self-test] [--uninstall]

Examples:
  curl -fsSL http://192.0.2.10:5344/remote-install.sh | bash -s -- --host 192.0.2.10
  curl -fsSL http://192.0.2.10:5344/remote-install.sh | bash -s -- --hosts "192.0.2.10 100.64.0.10"
  curl -fsSL http://192.0.2.10:5344/remote-install.sh | bash -s -- --host 192.0.2.10 --source claude_code
  curl -fsSL http://192.0.2.10:5344/remote-install.sh | bash -s -- --uninstall

Direct local checkout form, useful only when this repository exists on the remote machine:
  bash scripts/remote-install.sh --host 192.0.2.10
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --host)
      HOST="${2:-}"
      shift 2
      ;;
    --hosts)
      HOSTS="${2:-}"
      shift 2
      ;;
    --port)
      PORT="${2:-5342}"
      shift 2
      ;;
    --source)
      SOURCE="${2:-all}"
      shift 2
      ;;
    --uninstall)
      UNINSTALL="1"
      shift
      ;;
    --no-self-test)
      SELF_TEST="0"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      usage
      exit 2
      ;;
  esac
done

case "$SOURCE" in
  claude_code|codex|pi|opencode|all) ;;
  *)
    echo "--source must be claude_code, codex, pi, opencode, or all" >&2
    exit 2
    ;;
esac

if [ -z "$HOSTS" ] && [ -n "$HOST" ]; then
  HOSTS="$HOST"
fi

if [ "$UNINSTALL" = "0" ] && [ -z "$HOSTS" ]; then
  echo "--host or --hosts is required" >&2
  usage
  exit 2
fi

if command -v hostname >/dev/null 2>&1; then
  MACHINE="$(hostname -s 2>/dev/null || hostname)"
else
  MACHINE="remote"
fi

HOOK_DIR="${HOME}/.bitcat/hooks"
SENDER="${HOOK_DIR}/sender.sh"

write_sender() {
  mkdir -p "$HOOK_DIR"
  cat > "$SENDER" <<EOF
#!/usr/bin/env bash
# ${MARKER}
set -euo pipefail

MACHINE="${MACHINE}"
HOSTS="${HOSTS}"
PORT="${PORT}"
SOURCE="\${BITCAT_SOURCE:-claude_code}"
STATE_DIR="${HOOK_DIR}/state"
STATE_FILE="\${STATE_DIR}/monitor-state"
LOG_DIR="${HOOK_DIR}/logs"
LOG_FILE="\${LOG_DIR}/agent-hook-bridge.jsonl"
PROBE_INTERVAL_SEC="\${BITCAT_PROBE_INTERVAL_SEC:-45}"
CONNECT_TIMEOUT_SEC="\${BITCAT_CONNECT_TIMEOUT_SEC:-1}"
SEND_RETRIES="\${BITCAT_SEND_RETRIES:-1}"
TERMINAL_SEND_RETRIES="\${BITCAT_TERMINAL_SEND_RETRIES:-3}"
RETRY_DELAY_SEC="\${BITCAT_RETRY_DELAY_SEC:-0.5}"
LOG_MAX_BYTES="\${BITCAT_HOOK_LOG_MAX_BYTES:-1048576}"

raw=\$(cat || true)
if [ -z "\$raw" ]; then exit 0; fi

now_epoch() {
  date +%s 2>/dev/null || printf '0'
}

state_field() {
  key="\$1"
  [ -f "\$STATE_FILE" ] || return 0
  awk -F= -v key="\$key" '\$1 == key { print \$2; exit }' "\$STATE_FILE" 2>/dev/null || true
}

write_state() {
  status="\$1"
  host="\${2:-}"
  mkdir -p "\$STATE_DIR"
  {
    printf 'status=%s\n' "\$status"
    printf 'host=%s\n' "\$host"
    printf 'checked_at=%s\n' "\$(now_epoch)"
  } > "\$STATE_FILE"
}

json_escape() {
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import json, sys; print(json.dumps(sys.stdin.read())[1:-1])'
  else
    sed 's/\\/\\\\/g; s/"/\\"/g'
  fi
}

payload_field() {
  key="\$1"
  if command -v python3 >/dev/null 2>&1; then
    python3 -c '
import json, sys
key = sys.argv[1]
try:
    payload = json.load(sys.stdin)
    value = payload.get(key)
    print("" if value is None else str(value))
except Exception:
    pass
' "\$key" 2>/dev/null <<FIELD_EOF
\$raw
FIELD_EOF
  fi
}

# 终态事件决定卡片能否离开 running/waiting，绝不能因普通事件的失败退避而丢失。
hook_name=\$(payload_field hook_event_name)
[ -n "\$hook_name" ] || hook_name=\$(payload_field hookEventName)
is_terminal=0
case "\$hook_name" in
  Stop|SessionEnd|PostToolUse|PostToolUseFailure|TaskCompleted|SubagentStop) is_terminal=1 ;;
esac

log_event() {
  status="\$1"
  detail="\${2:-}"
  mkdir -p "\$LOG_DIR" 2>/dev/null || return 0
  if [ -f "\$LOG_FILE" ]; then
    size=\$(wc -c < "\$LOG_FILE" 2>/dev/null || printf '0')
    case "\$size" in ''|*[!0-9]*) size=0 ;; esac
    if [ "\$size" -gt "\$LOG_MAX_BYTES" ]; then
      mv -f "\$LOG_FILE" "\$LOG_FILE.1" 2>/dev/null || true
    fi
  fi
  ts=\$(date -u +"%Y-%m-%dT%H:%M:%SZ" 2>/dev/null || date)
  hook="\$hook_name"
  [ -n "\$hook" ] || hook=\$(payload_field hookEventName)
  session_id=\$(payload_field session_id)
  [ -n "\$session_id" ] || session_id=\$(payload_field sessionId)
  tool=\$(payload_field tool_name)
  [ -n "\$tool" ] || tool=\$(payload_field toolName)
  bytes=\$(printf '%s' "\$raw" | wc -c | tr -d ' ')
  printf '{"ts":"%s","source":"%s","machine":"%s","status":"%s","detail":"%s","hook":"%s","session_id":"%s","tool":"%s","bytes":%s}\n' \
    "\$(printf '%s' "\$ts" | json_escape)" \
    "\$(printf '%s' "\$SOURCE" | json_escape)" \
    "\$(printf '%s' "\$MACHINE" | json_escape)" \
    "\$(printf '%s' "\$status" | json_escape)" \
    "\$(printf '%s' "\$detail" | json_escape)" \
    "\$(printf '%s' "\$hook" | json_escape)" \
    "\$(printf '%s' "\$session_id" | json_escape)" \
    "\$(printf '%s' "\$tool" | json_escape)" \
    "\$bytes" >> "\$LOG_FILE" 2>/dev/null || true
}

can_attempt_network() {
  force="\${1:-0}"
  last_status="\$(state_field status)"
  checked_at="\$(state_field checked_at)"
  now="\$(now_epoch)"
  case "\$checked_at" in
    ''|*[!0-9]*) return 0 ;;
  esac
  case "\$PROBE_INTERVAL_SEC" in
    ''|*[!0-9]*) PROBE_INTERVAL_SEC=45 ;;
  esac
  if [ "\$force" != "1" ] && [ "\$last_status" = "down" ] && [ \$((now - checked_at)) -lt "\$PROBE_INTERVAL_SEC" ]; then
    return 1
  fi
  return 0
}

send_to_host() {
  host="\$1"
  if command -v nc >/dev/null 2>&1; then
    printf '%s' "\$envelope" | nc -w "\$CONNECT_TIMEOUT_SEC" "\$host" "\$PORT" >/dev/null 2>&1
    return \$?
  fi
  if command -v bash >/dev/null 2>&1; then
    bash -c 'cat > /dev/tcp/"\$0"/"\$1"' "\$host" "\$PORT" <<TCP_EOF >/dev/null 2>&1
\$envelope
TCP_EOF
    return \$?
  fi
  return 1
}

can_attempt_network "\$is_terminal" || exit 0

if command -v python3 >/dev/null 2>&1; then
  envelope=\$(SOURCE="\$SOURCE" MACHINE="\$MACHINE" python3 -c '
import json, os, sys
payload = json.loads(sys.stdin.read())
print(json.dumps({
  "schema": "bitcat.agent-hook.v1",
  "source": os.environ.get("SOURCE", "claude_code"),
  "machine": os.environ.get("MACHINE", "remote"),
  "payload": payload,
}, separators=(",", ":")))
' <<< "\$raw" 2>/dev/null || true)
else
  envelope=""
fi

if [ -z "\$envelope" ]; then
  envelope=\$(printf '{"schema":"bitcat.agent-hook.v1","source":"%s","machine":"%s","payload":%s}' "\$SOURCE" "\$MACHINE" "\$raw")
fi

retries=\$SEND_RETRIES
if [ "\$is_terminal" = "1" ]; then retries=\$TERMINAL_SEND_RETRIES; fi
case "\$retries" in ''|*[!0-9]*) retries=1 ;; esac
[ "\$retries" -lt 1 ] && retries=1
[ "\$retries" -gt 5 ] && retries=5

for host in \$(printf '%s' "\$HOSTS" | tr ',' ' '); do
  attempt=1
  while [ "\$attempt" -le "\$retries" ]; do
    if send_to_host "\$host"; then
      write_state up "\$host"
      log_event sent "\$host:\$PORT attempt=\$attempt/\$retries"
      exit 0
    fi
    if [ "\$attempt" -lt "\$retries" ]; then
      sleep "\$RETRY_DELAY_SEC" 2>/dev/null || sleep 1
    fi
    attempt=\$((attempt + 1))
  done
done
write_state down ""
log_event failed "all-targets-unreachable attempts=\$retries terminal=\$is_terminal"
exit 0
EOF
  chmod +x "$SENDER"
}

backup_file() {
  path="$1"
  if [ -f "$path" ]; then
    cp "$path" "${path}.bitcat-backup.$(date +%Y%m%d-%H%M%S)"
  fi
}

install_claude() {
  settings="${HOME}/.claude/settings.json"
  [ -d "${HOME}/.claude" ] || {
    echo "skip Claude Code: ~/.claude not found"
    return 0
  }
  mkdir -p "$(dirname "$settings")"
  [ -f "$settings" ] || printf '{}\n' > "$settings"
  backup_file "$settings"
  SETTINGS="$settings" SENDER="$SENDER" MARKER="$MARKER" KNOWN_MARKERS="$KNOWN_MARKERS" python3 - <<'PY'
import json, os
path = os.environ["SETTINGS"]
sender = os.environ["SENDER"]
marker = os.environ["MARKER"]
known_markers = {m for m in os.environ.get("KNOWN_MARKERS", marker).split(",") if m}
# 旧版安装器写过不带 marker 的 hook：命令指向 BitCat 自己的 sender 即视为可清理，
# 否则重装会在同一事件里追加第二份 hook。
old_sender_fragments = (".ai-pad/hooks/sender.sh", ".bitcat/hooks/sender.sh")
events = [
  ("UserPromptSubmit", None), ("SessionStart", None),
  ("PreToolUse", "*"), ("PostToolUse", "*"), ("PostToolUseFailure", "*"),
  ("PostToolBatch", None), ("PermissionRequest", "*"), ("PermissionDenied", "*"),
  ("PreCompact", "auto"), ("PreCompact", "manual"), ("Stop", None),
  ("StopFailure", None), ("SubagentStart", None), ("SubagentStop", None),
  ("TaskCreated", None), ("TaskCompleted", None), ("SessionEnd", None),
  ("Notification", None),
]
try:
    with open(path, "r", encoding="utf-8") as f:
        root = json.load(f)
except Exception:
    root = {}
hooks = root.setdefault("hooks", {})
hook = {"type": "command", "command": f'BITCAT_SOURCE=claude_code bash "{sender}"', "bitcat_marker": marker}
removed = 0
def is_stale_hook(value):
    if not isinstance(value, dict):
        return False
    command = value.get("command")
    return (
        value.get("bitcat_marker") in known_markers
        or value.get("ai_pad_marker") in known_markers
        or (isinstance(command, str) and any(f in command for f in old_sender_fragments))
    )
for event, groups in list(hooks.items()):
    if not isinstance(groups, list):
        continue
    before = len(groups)
    groups[:] = [g for g in groups if not is_stale_hook(g)]
    removed += before - len(groups)
    for group in groups:
        if isinstance(group, dict) and isinstance(group.get("hooks"), list):
            before_hooks = len(group["hooks"])
            group["hooks"] = [h for h in group["hooks"] if not is_stale_hook(h)]
            removed += before_hooks - len(group["hooks"])
    hooks[event] = [g for g in groups if not (isinstance(g, dict) and g.get("hooks") == [])]
    if hooks[event] == []:
        hooks.pop(event, None)
for event, matcher in events:
    groups = hooks.setdefault(event, [])
    group = next((g for g in groups if isinstance(g, dict) and g.get("matcher") == matcher and isinstance(g.get("hooks"), list)), None)
    if group is None:
        group = {"hooks": []}
        if matcher is not None:
            group["matcher"] = matcher
        groups.append(group)
    group["hooks"].append(dict(hook))
with open(path, "w", encoding="utf-8") as f:
    json.dump(root, f, indent=2, ensure_ascii=False)
    f.write("\n")
print(f"repaired Claude Code hooks: removed {removed} stale BitCat hook(s)")
PY
  echo "installed Claude Code remote hooks"
}

install_codex() {
  config="${HOME}/.codex/config.toml"
  [ -d "${HOME}/.codex" ] || {
    echo "skip Codex: ~/.codex not found"
    return 0
  }
  mkdir -p "$(dirname "$config")"
  [ -f "$config" ] || : > "$config"
  backup_file "$config"
  tmp="${config}.tmp.$$"
  awk -v markers="$KNOWN_MARKERS" '
    BEGIN {
      n = split(markers, parts, ",")
      for (i = 1; i <= n; i++) known[parts[i]] = 1
    }
    {
      for (marker in known) {
        if ($0 ~ ("# " marker " begin")) { skip=1; removed=1; next }
        if ($0 ~ ("# " marker " end")) { skip=0; next }
      }
      if (!skip) print
    }
    END {
      if (removed) print "repaired Codex hooks: removed stale BitCat block(s)" > "/dev/stderr"
    }
  ' "$config" > "$tmp"
  cat >> "$tmp" <<EOF

# ${MARKER} begin
[[hooks.UserPromptSubmit]]
[[hooks.UserPromptSubmit.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.SessionStart]]
[[hooks.SessionStart.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.PreToolUse]]
matcher = "*"
[[hooks.PreToolUse.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.PermissionRequest]]
matcher = "*"
[[hooks.PermissionRequest.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.PostToolUse]]
matcher = "*"
[[hooks.PostToolUse.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.PreCompact]]
matcher = "*"
[[hooks.PreCompact.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.PostCompact]]
matcher = "*"
[[hooks.PostCompact.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

[[hooks.Stop]]
[[hooks.Stop.hooks]]
type = "command"
command = "BITCAT_SOURCE=codex bash ${SENDER}"
commandLinux = "BITCAT_SOURCE=codex bash ${SENDER}"
timeout = 5
bitcat_marker = "${MARKER}"

# ${MARKER} end
EOF
  mv "$tmp" "$config"
  echo "installed Codex remote hooks"
}

write_watcher() {
  target="$1"
  kind="$2"
  hosts_js=$(printf '%s' "$HOSTS" | tr ',' ' ' | awk '{for(i=1;i<=NF;i++) printf "\"%s\"%s", $i, (i<NF?", ":"")}')
  if [ -f "$target" ] && ! head -1 "$target" | grep -Eq "bitcat-(pi|opencode)-watch"; then
    cp "$target" "${target}.bitcat-backup.$(date +%Y%m%d-%H%M%S)"
  fi
  tmp="${target}.tmp.$$"
  if [ "$kind" = "pi" ]; then
    cat > "$tmp" <<'EOF'
// bitcat-pi-watch — Installed by BitCat. Read-only remote session watcher.
// 协议: docs/research/pi-opencode-agent-watch-protocol.md
// 与本地安装器（app/src/pi_hooks.rs）同一事件集；远程版把目标换成 Windows 主机列表。
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { createConnection } from "node:net";
import { hostname } from "node:os";

const HOSTS = [__HOSTS__];
const PORT = __PORT__;
const CONNECT_TIMEOUT_MS = 500;
const PROBE_INTERVAL_MS = 45_000;
const EVENTS = [
  "session_start",
  "before_agent_start",
  "agent_start",
  "agent_settled",
  "tool_execution_start",
  "tool_execution_end",
  "message_end",
  "session_compact",
  "session_shutdown",
] as const;

export default function (pi: ExtensionAPI) {
  let preferred = 0;
  let downUntil = 0;
  const send = (name: string, data: unknown, ctx: any) => {
    try {
      if (Date.now() < downUntil) return;
      const envelope = {
        schema: "bitcat.agent-hook.v1",
        source: "pi",
        machine: hostname(),
        payload: {
          schema: "bitcat-pi-watch/1",
          event: name,
          session_id: ctx?.sessionManager?.getSessionId?.(),
          cwd: ctx?.cwd,
          data,
        },
      };
      const body = JSON.stringify(envelope);
      // pi 约束 factory 不得启动后台资源：每个事件一次性建连，发完即销毁。
      const attempt = (i: number) => {
        if (i >= HOSTS.length) {
          downUntil = Date.now() + PROBE_INTERVAL_MS;
          return;
        }
        const idx = (preferred + i) % HOSTS.length;
        const socket = createConnection(PORT, HOSTS[idx]);
        let settled = false;
        const fail = () => {
          if (settled) return;
          settled = true;
          socket.destroy();
          attempt(i + 1);
        };
        socket.setTimeout(CONNECT_TIMEOUT_MS, fail);
        socket.on("error", fail);
        socket.on("connect", () => {
          if (settled) return;
          settled = true;
          preferred = idx;
          socket.end(body, () => socket.destroy());
        });
      };
      attempt(0);
    } catch {
      // 只读观察：转发失败不影响 pi。
    }
  };
  for (const name of EVENTS) {
    pi.on(name as any, ((event: any, ctx: any) => {
      send(name, event, ctx);
    }) as any);
  }
}
EOF
  else
    cat > "$tmp" <<'EOF'
// bitcat-opencode-watch — Installed by BitCat. Read-only remote session watcher.
// 协议: docs/research/pi-opencode-agent-watch-protocol.md
// 与本地安装器（app/src/opencode_hooks.rs）同一事件集；远程版把目标换成 Windows 主机列表。
import { createConnection } from "node:net";
import { hostname } from "node:os";

const HOSTS = [__HOSTS__];
const PORT = __PORT__;
const CONNECT_TIMEOUT_MS = 500;
const PROBE_INTERVAL_MS = 45_000;
const WATCH_EVENTS = new Set([
  "session.created",
  "session.updated",
  "session.status",
  "session.idle",
  "session.error",
  "session.deleted",
  "session.compacted",
  "message.part.updated",
  "permission.asked",
  "permission.replied",
]);

const directories = new Map();
let preferred = 0;
let downUntil = 0;

function send(event, directory) {
  try {
    if (Date.now() < downUntil) return;
    const envelope = {
      schema: "bitcat.agent-hook.v1",
      source: "opencode",
      machine: hostname(),
      payload: {
        schema: "bitcat-opencode-watch/1",
        event,
        directory,
      },
    };
    const body = JSON.stringify(envelope);
    const attempt = (i) => {
      if (i >= HOSTS.length) {
        downUntil = Date.now() + PROBE_INTERVAL_MS;
        return;
      }
      const idx = (preferred + i) % HOSTS.length;
      const socket = createConnection(PORT, HOSTS[idx]);
      let settled = false;
      const fail = () => {
        if (settled) return;
        settled = true;
        socket.destroy();
        attempt(i + 1);
      };
      socket.setTimeout(CONNECT_TIMEOUT_MS, fail);
      socket.on("error", fail);
      socket.on("connect", () => {
        if (settled) return;
        settled = true;
        preferred = idx;
        socket.end(body, () => socket.destroy());
      });
    };
    attempt(0);
  } catch {
    // 只读观察：转发失败不影响 opencode。
  }
}

export const BitcatWatch = async ({ directory }) => {
  return {
    event: async ({ event }) => {
      if (!event || !WATCH_EVENTS.has(event.type)) return;
      const props = event.properties ?? {};
      const sessionID = props.sessionID ?? props.sessionId;
      if (!sessionID) return;
      const infoDirectory = props.info?.directory;
      if (infoDirectory) directories.set(sessionID, infoDirectory);
      send(event, infoDirectory ?? directories.get(sessionID) ?? directory);
    },
    "tool.execute.before": async (input, output) => {
      const dir = directories.get(input.sessionID) ?? directory;
      send(
        {
          id: "bitcat-" + input.callID + "-before",
          type: "tool.execute.before",
          properties: {
            sessionID: input.sessionID,
            tool: input.tool,
            args: output?.args,
          },
        },
        dir,
      );
      return output;
    },
    "tool.execute.after": async (input) => {
      const dir = directories.get(input.sessionID) ?? directory;
      send(
        {
          id: "bitcat-" + input.callID + "-after",
          type: "tool.execute.after",
          properties: {
            sessionID: input.sessionID,
            tool: input.tool,
            args: input.args,
          },
        },
        dir,
      );
    },
  };
};
EOF
  fi
  sed -e "s/__HOSTS__/${hosts_js}/" -e "s/__PORT__/${PORT}/" "$tmp" > "${tmp}.out"
  mv -f "${tmp}.out" "$target"
  rm -f "$tmp"
}

install_pi() {
  if [ -n "${PI_CODING_AGENT_DIR:-}" ]; then
    agent_dir="$PI_CODING_AGENT_DIR"
  elif [ -d "${HOME}/.pi" ]; then
    agent_dir="${HOME}/.pi/agent"
  else
    echo "skip pi: ~/.pi not found"
    return 0
  fi
  target="${agent_dir}/extensions/bitcat-watch.ts"
  mkdir -p "$(dirname "$target")"
  write_watcher "$target" "pi"
  echo "installed pi remote watcher: $target"
}

install_opencode() {
  config_dir="${XDG_CONFIG_HOME:-${HOME}/.config}/opencode"
  [ -d "$config_dir" ] || {
    echo "skip opencode: $config_dir not found"
    return 0
  }
  target="${config_dir}/plugins/bitcat-watch.js"
  mkdir -p "$(dirname "$target")"
  write_watcher "$target" "opencode"
  echo "installed opencode remote watcher: $target"
}

uninstall_all() {
  if [ -f "${HOME}/.claude/settings.json" ] && command -v python3 >/dev/null 2>&1; then
    SETTINGS="${HOME}/.claude/settings.json" MARKER="$MARKER" KNOWN_MARKERS="$KNOWN_MARKERS" python3 - <<'PY'
import json, os
path = os.environ["SETTINGS"]
marker = os.environ["MARKER"]
known_markers = {m for m in os.environ.get("KNOWN_MARKERS", marker).split(",") if m}
# 旧版安装器写过不带 marker 的 hook：命令指向 BitCat 自己的 sender 即视为可清理，
# 否则重装会在同一事件里追加第二份 hook。
old_sender_fragments = (".ai-pad/hooks/sender.sh", ".bitcat/hooks/sender.sh")
with open(path, "r", encoding="utf-8") as f:
    root = json.load(f)
hooks = root.get("hooks", {})
def is_stale_hook(value):
    if not isinstance(value, dict):
        return False
    command = value.get("command")
    return (
        value.get("bitcat_marker") in known_markers
        or value.get("ai_pad_marker") in known_markers
        or (isinstance(command, str) and any(f in command for f in old_sender_fragments))
    )
for event, groups in list(hooks.items()):
    if not isinstance(groups, list):
        continue
    groups[:] = [g for g in groups if not is_stale_hook(g)]
    for group in groups:
        if isinstance(group, dict) and isinstance(group.get("hooks"), list):
            group["hooks"] = [h for h in group["hooks"] if not is_stale_hook(h)]
    hooks[event] = [g for g in groups if not (isinstance(g, dict) and g.get("hooks") == [])]
with open(path, "w", encoding="utf-8") as f:
    json.dump(root, f, indent=2, ensure_ascii=False)
    f.write("\n")
PY
  fi
  if [ -f "${HOME}/.codex/config.toml" ]; then
    tmp="${HOME}/.codex/config.toml.tmp.$$"
    awk -v markers="$KNOWN_MARKERS" '
      BEGIN {
        n = split(markers, parts, ",")
        for (i = 1; i <= n; i++) known[parts[i]] = 1
      }
      {
        for (marker in known) {
          if ($0 ~ ("# " marker " begin")) { skip=1; next }
          if ($0 ~ ("# " marker " end")) { skip=0; next }
        }
        if (!skip) print
      }
    ' "${HOME}/.codex/config.toml" > "$tmp"
    mv "$tmp" "${HOME}/.codex/config.toml"
  fi
  for watcher in "${PI_CODING_AGENT_DIR:-${HOME}/.pi/agent}/extensions/bitcat-watch.ts" "${XDG_CONFIG_HOME:-${HOME}/.config}/opencode/plugins/bitcat-watch.js"; do
    if [ -f "$watcher" ] && head -1 "$watcher" | grep -Eq "bitcat-(pi|opencode)-watch"; then
      rm -f "$watcher"
    fi
  done
  rm -f "$SENDER"
  echo "removed BitCat remote hooks"
}

send_self_test() {
  [ "$SELF_TEST" = "1" ] || return 0
  test_source="$SOURCE"
  if [ "$test_source" = "all" ]; then
    if [ -d "${HOME}/.codex" ]; then
      test_source="codex"
    elif [ -d "${HOME}/.claude" ]; then
      test_source="claude_code"
    elif [ -d "${HOME}/.pi" ]; then
      test_source="pi"
    elif [ -d "${XDG_CONFIG_HOME:-${HOME}/.config}/opencode" ]; then
      test_source="opencode"
    else
      test_source="codex"
    fi
  fi
  cwd="$(pwd 2>/dev/null || printf '%s' "$HOME")"
  if command -v python3 >/dev/null 2>&1; then
    envelope="$(BITCAT_SOURCE="$test_source" MACHINE="$MACHINE" CWD="$cwd" python3 - <<'PY' 2>/dev/null || true
import json, os
source = os.environ.get("BITCAT_SOURCE", "codex")
machine = os.environ.get("MACHINE", "remote")
cwd = os.environ.get("CWD", "")
sid = "bitcat-remote-self-test-" + machine
# 自测用「收尾」事件，让卡片落到 Done，而不是永久停在 working 占位。
if source == "pi":
    payload = {
        "schema": "bitcat-pi-watch/1",
        "event": "agent_settled",
        "session_id": sid,
        "cwd": cwd,
        "data": {"type": "agent_settled"},
    }
elif source == "opencode":
    payload = {
        "schema": "bitcat-opencode-watch/1",
        "event": {
            "id": "bitcat-self-test",
            "type": "session.idle",
            "properties": {"sessionID": sid},
        },
        "directory": cwd,
    }
else:
    payload = {
        "session_id": sid,
        "hook_event_name": "Stop",
        "cwd": cwd,
        "last_assistant_message": "BitCat remote hook self-test",
    }
print(json.dumps({
  "schema": "bitcat.agent-hook.v1",
  "source": source,
  "machine": machine,
  "payload": payload,
}, separators=(",", ":")))
PY
)"
  else
    case "$test_source" in
      pi|opencode)
        echo "remote self-test: skipped, python3 is required to build the $test_source payload" >&2
        return 0
        ;;
    esac
    envelope="$(printf '{"schema":"bitcat.agent-hook.v1","source":"%s","machine":"%s","payload":{"session_id":"bitcat-remote-self-test-%s","hook_event_name":"Stop","cwd":"%s","last_assistant_message":"BitCat remote hook self-test"}}' "$test_source" "$MACHINE" "$MACHINE" "$cwd")"
  fi
  [ -n "$envelope" ] || {
    echo "remote self-test: skipped, could not build payload" >&2
    return 0
  }
  for host in $(printf '%s' "$HOSTS" | tr ',' ' '); do
    if command -v nc >/dev/null 2>&1; then
      printf '%s' "$envelope" | nc -w 2 "$host" "$PORT" >/dev/null 2>&1 && {
        echo "remote self-test: sent to $host:$PORT"
        return 0
      }
    elif command -v bash >/dev/null 2>&1; then
      bash -c 'cat > /dev/tcp/"$0"/"$1"' "$host" "$PORT" <<TCP_EOF >/dev/null 2>&1 && {
$envelope
TCP_EOF
        echo "remote self-test: sent to $host:$PORT"
        return 0
      }
    fi
  done
  echo "remote self-test: could not reach any target on port $PORT" >&2
  return 0
}

if [ "$UNINSTALL" = "1" ]; then
  uninstall_all
  exit 0
fi

case "$SOURCE" in
  claude_code|codex|all) write_sender ;;
esac
case "$SOURCE" in
  claude_code) install_claude ;;
  codex) install_codex ;;
  pi) install_pi ;;
  opencode) install_opencode ;;
  all)
    install_claude
    install_codex
    install_pi
    install_opencode
    ;;
esac

send_self_test
echo "remote watch sender: $SENDER"
echo "targets: $HOSTS -> $PORT"
echo "machine: $MACHINE"
