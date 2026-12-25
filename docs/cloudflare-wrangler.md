# Cloudflare Wrangler 部署文档

本项目服务端完全托管在 Cloudflare 上，由单个 **Cloudflare Worker** 统一提供：
- 前端监控面板（Cloudflare Workers Static Assets，目录 `worker/public/`）
- Agent 数据上报 & 日志任务调度 API（`/api/agent/*`）
- 面板查询与日志下发 API（`/api/hosts*`、`/api/logs/*`）
- 历史状态与日志记录持久化（**Cloudflare D1** SQLite 数据库）
- 过期历史数据自动清理（**Cloudflare Cron Triggers**，每 6 小时执行一次）

下面按步骤说明如何使用 `wrangler` 完成本地联调与线上部署。

---

## 1. 环境准备与登录

确保本机已安装 Node.js（推荐 v20+），进入 `worker/` 目录安装依赖：

```bash
cd worker
npm install
```

登录你的 Cloudflare 账号（会打开浏览器完成 OAuth 授权）：

```bash
npx wrangler login
```

验证登录状态：

```bash
npx wrangler whoami
```

---

## 2. 创建 Cloudflare D1 数据库

执行以下命令创建 D1 数据库：

```bash
npx wrangler d1 create linux-monitor-db
```

命令执行后会输出类似如下的配置片段，复制其中的 `database_id`：

```toml
[[d1_databases]]
binding = "DB"
database_name = "linux-monitor-db"
database_id = "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"
```

打开 `worker/wrangler.toml`，将 `database_id` 替换为你刚刚创建出来的真实 ID：

```toml
[[d1_databases]]
binding = "DB"
database_name = "linux-monitor-db"
database_id = "你的真实-database-id"
migrations_dir = "migrations"
```

---

## 3. 执行数据库表结构迁移

将 `worker/migrations/0001_init.sql` 应用到远端 D1 数据库（创建 `hosts`、`metrics`、`log_queries` 表及索引）：

```bash
npm run db:migrate:remote
# 等价于：npx wrangler d1 migrations apply linux-monitor-db --remote
```

验证表是否创建成功：

```bash
npx wrangler d1 execute linux-monitor-db --remote \
  --command "SELECT name FROM sqlite_master WHERE type='table';"
```

---

## 4. 配置 Worker 密钥（Secrets）

先生成两个强随机令牌（在 macOS/Linux 上可用 `openssl`）：

```bash
openssl rand -hex 32
```

### 4.1 配置 `AGENT_TOKEN`（必填）

Linux Agent 上报指标和轮询日志任务时使用该令牌认证：

```bash
npx wrangler secret put AGENT_TOKEN
```

按提示粘贴生成的随机令牌即可。

### 4.2 配置 `DASHBOARD_TOKEN`（强烈推荐）

用于保护前端监控面板和远程日志查询接口。若设置该密钥，访问网页时会自动弹出登录框要求输入令牌；若不设置则面板为公开可访问状态。

```bash
npx wrangler secret put DASHBOARD_TOKEN
```

---

## 5. 部署上线

执行一键部署（同时发布 Worker API 与 `worker/public/` 静态前端页面）：

```bash
npm run deploy
# 等价于：npx wrangler deploy
```

部署完成后，Wrangler 会输出线上访问地址，例如：

```text
Published linux-monitor
  https://linux-monitor.<your-subdomain>.workers.dev
```

检查健康接口是否正常：

```bash
curl https://linux-monitor.<your-subdomain>.workers.dev/api/health
# 返回：{"ok":true,"ts":...}
```

---

## 6. 本地开发与联调（可选）

部署前可以在本机使用 Wrangler 模拟 D1 和 Worker 全套环境：

1. 在 `worker/` 下创建本地密钥文件 `.dev.vars`（已在 `.gitignore` 中忽略，不会提交到 Git）：

   ```ini
   AGENT_TOKEN=dev-agent-token
   DASHBOARD_TOKEN=dev-dashboard-token
   ```

2. 初始化本地模拟 D1 数据库：

   ```bash
   cd worker
   npm run db:migrate:local
   ```

3. 启动本地开发服务器（默认监听 `http://127.0.0.1:8787`）：

   ```bash
   npm run dev
   ```

4. 在另一个终端启动 Rust Agent 上报一次测试数据：

   ```bash
   cargo run --manifest-path agent/Cargo.toml -- \
     --server http://127.0.0.1:8787 \
     --token dev-agent-token \
     --once
   ```

5. 浏览器打开 `http://127.0.0.1:8787`，输入 `dev-dashboard-token` 即可看到节点与指标！

---

## 7. 配置自定义域名（可选）

在 `worker/wrangler.toml` 末尾添加：

```toml
routes = [
  { pattern = "monitor.yourdomain.com", custom_domain = true }
]
```

然后重新运行 `npx wrangler deploy`，Cloudflare 会自动签发 TLS 证书并配置 DNS 记录（前提是 `yourdomain.com` 托管在当前 Cloudflare 账号下）。

---

## 8. 参数调优与免费额度估算

可在 `worker/wrangler.toml` 的 `[vars]` 中按需调整：

| 变量 | 默认值 | 说明 |
|------|--------|------|
| `RETENTION_DAYS` | `30` | 历史指标保留天数，超出后由 Cron 自动清理 |
| `LOG_RETENTION_DAYS` | `7` | 历史日志查询结果保留天数 |
| `ONLINE_THRESHOLD_SECS` | `90` | 超过该秒数未收到上报则判定主机离线 |

### Cloudflare Free Tier 额度参考

- **Workers Free**：100,000 次请求 / 天
- **D1 Free**：500 万次行读取 / 天，10 万次行写入 / 天，5 GB 存储

单台 Linux 主机在默认参数（`interval=30s`，`poll-interval=10s`）下：
- 每天指标上报：2,880 次请求（约 5,760 次 D1 写入）
- 每天日志轮询：8,640 次请求（仅 D1 只读查询）
- 合计约 **11,520 次 Worker 请求 / 天**，免费额度即可轻松支撑 **6~8 台主机**。
- 如果有更多主机，可将 Agent 启动参数调整为 `--interval 60 --poll-interval 0`（仅在心跳上报时拉取日志任务），单台主机每天仅消耗 **1,440 次请求**，免费额度可支撑 **50+ 台主机**。

---

## 9. 常用运维命令

```bash
# 查看 Worker 线上实时日志
npx wrangler tail

# 查看当前已注册的主机数量与指标行数
npx wrangler d1 execute linux-monitor-db --remote \
  --command "SELECT (SELECT COUNT(*) FROM hosts) AS hosts, (SELECT COUNT(*) FROM metrics) AS metrics;"

# 手动测试 Cron 清理（本地 dev 模式）
curl "http://127.0.0.1:8787/__scheduled?cron=0+*/6+*+*+*"
```
