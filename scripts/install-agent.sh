#!/usr/bin/env bash
set -euo pipefail

# 用法示例：
#   curl -fsSL https://raw.githubusercontent.com/<OWNER>/<REPO>/main/scripts/install-agent.sh | \
#     sudo REPO="<OWNER>/<REPO>" MONITOR_SERVER_URL="https://xxx.workers.dev" MONITOR_TOKEN="xxx" bash

REPO="${REPO:-bighu630/linux_monitor_on_cloudflare}"
VERSION="${VERSION:-latest}"
INSTALL_BIN="/usr/local/bin/linux-monitor-agent"
CONFIG_DIR="/etc/linux-monitor"
CONFIG_FILE="${CONFIG_DIR}/agent.env"
SERVICE_FILE="/etc/systemd/system/linux-monitor-agent.service"

if [[ -z "${REPO}" ]]; then
  echo "错误：请设置 REPO=\"<github-owner>/<repo-name>\"" >&2
  exit 1
fi

ARCH="$(uname -m)"
case "${ARCH}" in
  x86_64|amd64)
    TARGET="x86_64-unknown-linux-musl"
    ;;
  aarch64|arm64)
    TARGET="aarch64-unknown-linux-musl"
    ;;
  *)
    echo "错误：暂不支持的架构 ${ARCH}（仅支持 x86_64 / aarch64）" >&2
    exit 1
    ;;
esac

if [[ "${VERSION}" == "latest" ]]; then
  DOWNLOAD_URL="https://github.com/${REPO}/releases/latest/download/linux-monitor-agent-${TARGET}.tar.gz"
else
  DOWNLOAD_URL="https://github.com/${REPO}/releases/download/${VERSION}/linux-monitor-agent-${TARGET}.tar.gz"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "==> 下载 ${DOWNLOAD_URL}"
curl -fsSL "${DOWNLOAD_URL}" -o "${TMP_DIR}/agent.tar.gz"

echo "==> 解压并安装到 ${INSTALL_BIN}"
tar -xzf "${TMP_DIR}/agent.tar.gz" -C "${TMP_DIR}"
install -m 0755 "${TMP_DIR}/linux-monitor-agent" "${INSTALL_BIN}"

mkdir -p "${CONFIG_DIR}"
if [[ ! -f "${CONFIG_FILE}" ]]; then
  cat > "${CONFIG_FILE}" <<CFG
MONITOR_SERVER_URL=${MONITOR_SERVER_URL:-https://your-worker.workers.dev}
MONITOR_TOKEN=${MONITOR_TOKEN:-replace-with-agent-token}
MONITOR_REPORT_INTERVAL=${MONITOR_REPORT_INTERVAL:-30}
MONITOR_POLL_INTERVAL=${MONITOR_POLL_INTERVAL:-10}
MONITOR_LOG_ALLOW_DIRS=${MONITOR_LOG_ALLOW_DIRS:-/var/log}
CFG
  chmod 0600 "${CONFIG_FILE}"
  echo "==> 已创建配置文件 ${CONFIG_FILE}"
else
  echo "==> 保留现有配置文件 ${CONFIG_FILE}"
fi

if command -v systemctl >/dev/null 2>&1; then
  cat > "${SERVICE_FILE}" <<'UNIT'
[Unit]
Description=Linux Monitor Agent (Cloudflare Workers)
Documentation=https://github.com/bighu630/linux_monitor_on_cloudflare
After=network-online.target
Wants=network-online.target
StartLimitIntervalSec=0

[Service]
Type=simple
EnvironmentFile=/etc/linux-monitor/agent.env
ExecStart=/usr/local/bin/linux-monitor-agent
Restart=always
RestartSec=5
StandardOutput=journal
StandardError=journal
SyslogIdentifier=linux-monitor-agent
MemoryMax=32M
CPUQuota=10%
TasksMax=16
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadOnlyPaths=-/var/log
CapabilityBoundingSet=CAP_DAC_READ_SEARCH CAP_SYSLOG
AmbientCapabilities=

[Install]
WantedBy=multi-user.target
UNIT

  systemctl daemon-reload
  systemctl enable --now linux-monitor-agent
  echo "==> systemd 服务已启动，可使用以下命令查看日志："
  echo "    journalctl -u linux-monitor-agent -f"
else
  echo "==> 未检测到 systemd，可手动运行：linux-monitor-agent --config ${CONFIG_FILE}"
fi
