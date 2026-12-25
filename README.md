# Linux Monitor on Cloudflare

一个轻量级的 Linux 服务器监控与远程日志查询面板：
- **全量托管在 Cloudflare**：前端页面、API 服务、历史监控指标、日志查询记录全部运行和存储在 **Cloudflare Workers + D1** 上，零自建数据库成本。
- **超轻量 Rust Agent**：Linux 端服务采用纯 Rust 编写，无异步运行时（无 `tokio`）、无系统 OpenSSL 依赖、直接读取 `/proc` 与 `statvfs`，静态编译体积约 **1.3~2.0 MB**，内存占用仅 **数 MB**，CPU 几乎为 0%。
- **无需开放入站端口的远程日志查询**：通过 Cloudflare D1 任务队列实现 `journalctl`、`dmesg`、`/var/log/...` 远程日志拉取，NAT/内网主机也能安全查日志。
- **完整的 GitHub Actions 自动发版**：推送 `v*` 标签自动交叉编译 `x86_64` 与 `aarch64` 静态 musl Linux 包并发布 GitHub Release。

---

## 架构概览

```text
┌──────────────────────────────┐        HTTPS Outbound         ┌────────────────────────────────────┐
│  Linux Server(s)             │  POST /api/agent/report       │  Cloudflare Worker (wrangler)      │
│  linux-monitor-agent (Rust)  │ ────────────────────────────► │  - /api/agent/*  (AGENT_TOKEN)     │
│  - /proc & statvfs 指标采集   │ ◄──────────────────────────── │  - /api/hosts/*  (DASHBOARD_TOKEN) │
│  - journalctl/dmesg/file 查询 │   返回待执行的日志查询任务       │  - Static Assets (worker/public/)  │
│  - 无需开放任何入站端口        │  POST /api/agent/log-result   │  - Cron Trigger  (自动清理过期数据)  │
└──────────────────────────────┘ ────────────────────────────► └─────────────────┬──────────────────┘
                                                                                 │
                                                                                 ▼
                                                               ┌────────────────────────────────────┐
                                                               │  Cloudflare D1 (SQLite)            │
                                                               │  - hosts        节点元数据与在线状态  │
                                                               │  - metrics      历史监控时序指标     │
                                                               │  - log_queries  日志查询任务与历史   │
                                                               └────────────────────────────────────┘
```

## 核心功能

- **实时状态与历史趋势**：CPU 使用率、内存与 Swap 使用率、系统负载（1m/5m/15m）、网络吞吐（RX/TX）、磁盘各挂载点占用、运行时间与进程数。
- **多时间维度自动降采样**：支持 `1H` / `6H` / `24H` / `7D` / `30D` 历史视图，长周期自动按时间桶在 D1 中聚合，图表清晰流畅。
- **交互式可视化前端**：纯原生轻量 SVG 图表（支持浅色/深色主题切换、悬停十字准星与详细提示、一键切换数据表格视图）。
- **安全远程日志查询**：
  - 支持 `journalctl`（按 Unit、时间窗口、日志级别筛选）、`dmesg`、以及白名单目录下的日志文件（默认仅允许 `/var/log`，防路径穿越、从文件末尾高效读取大文件、自动关键词过滤与输出截断）。
  - 所有查询历史保存在 Cloudflare D1 中，支持随时回看、复制和下载 `.log`。

---

## 目录结构

```text
.
├── agent/                          # Rust 轻量 Linux Agent
│   ├── Cargo.toml
│   └── src/                        # main.rs / config.rs / metrics.rs / logs.rs / client.rs
├── worker/                         # Cloudflare Worker + D1 + 前端静态页面
│   ├── wrangler.toml               # Wrangler 部署配置
│   ├── migrations/0001_init.sql    # D1 数据库表结构
│   ├── src/                        # Worker TypeScript 源码
│   ├── test/                       # Vitest 单元测试
│   └── public/                     # 前端监控面板 (HTML/CSS/JS)
├── deploy/                         # systemd service 单元文件与环境变量模板
├── scripts/install-agent.sh        # Linux 一键安装脚本
├── .github/workflows/              # CI、Linux Rust 自动发版、Worker 部署工作流
└── docs/
    ├── cloudflare-wrangler.md      # Cloudflare Wrangler 完整部署手册
    └── github-actions.md           # GitHub Actions 自动构建与发版文档
```

---

## 快速开始

### 第一步：使用 Wrangler 部署 Cloudflare 服务

详细步骤请参阅 **[`docs/cloudflare-wrangler.md`](docs/cloudflare-wrangler.md)**，核心命令如下：

```bash
cd worker
npm install
npx wrangler login

# 1. 创建 D1 数据库，并将输出的 database_id 填入 worker/wrangler.toml
npx wrangler d1 create linux-monitor-db

# 2. 初始化远端 D1 表结构
npm run db:migrate:remote

# 3. 配置 Agent 认证密钥 & 面板访问密钥
npx wrangler secret put AGENT_TOKEN
npx wrangler secret put DASHBOARD_TOKEN

# 4. 部署 Worker 与前端页面
npm run deploy
```

### 第二步：在 Linux 服务器安装并启动 Rust Agent

#### 方式 A：使用 GitHub Release 一键安装（推荐）

当你推送过 `v*` 标签生成 Release 后，在目标 Linux 主机上执行：

```bash
curl -fsSL https://raw.githubusercontent.com/<OWNER>/<REPO>/main/scripts/install-agent.sh | \
  sudo REPO="<OWNER>/<REPO>" \
       MONITOR_SERVER_URL="https://linux-monitor.<your-subdomain>.workers.dev" \
       MONITOR_TOKEN="<你的-AGENT_TOKEN>" \
       bash
```

#### 方式 B：手动下载或源码编译部署

```bash
# 从源码编译（体积优化）
cd agent
cargo build --release

# 安装二进制与配置文件
sudo install -m 0755 target/release/linux-monitor-agent /usr/local/bin/linux-monitor-agent
sudo mkdir -p /etc/linux-monitor
sudo cp ../deploy/agent.env.example /etc/linux-monitor/agent.env
sudo chmod 600 /etc/linux-monitor/agent.env
# 编辑 /etc/linux-monitor/agent.env 填入 MONITOR_SERVER_URL 与 MONITOR_TOKEN

# 注册并启动 systemd 服务
sudo cp ../deploy/linux-monitor-agent.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now linux-monitor-agent

# 查看运行日志
journalctl -u linux-monitor-agent -f
```

### 第三步：通过 GitHub Actions 自动构建发版

完整说明请参阅 **[`docs/github-actions.md`](docs/github-actions.md)**：

```bash
git tag v0.1.0
git push origin v0.1.0
```

推送标签后，GitHub Actions 会自动编译 `x86_64-unknown-linux-musl` 和 `aarch64-unknown-linux-musl` 静态包并发布到 GitHub Releases。

---

## 安全设计说明

- **恒定时间 Token 校验**：Worker 对 `AGENT_TOKEN` 与 `DASHBOARD_TOKEN` 均使用 SHA-256 哈希后的恒定时间比较。
- **防命令注入**：Rust Agent 不调用任何 `sh -c`，所有日志命令参数（`unit`、`since`、`level`）均做严格字符集与防 flag 注入校验。
- **文件日志沙箱**：`file` 模式对目标路径做 `canonicalize` 解析，强制校验其位于 `MONITOR_LOG_ALLOW_DIRS`（默认 `/var/log`）白名单内，杜绝 `../` 路径穿越。
- **systemd 资源与权限隔离**：自带 `MemoryMax=32M`、`CPUQuota=10%`、`ProtectSystem=strict` 等 systemd 安全加固配置。
