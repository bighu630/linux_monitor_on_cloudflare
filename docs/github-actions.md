# GitHub Actions 自动化构建与发布文档

本仓库在 `.github/workflows/` 中提供了 3 个自动化工作流：

| 工作流文件 | 触发方式 | 用途 |
|-----------|----------|------|
| `.github/workflows/release.yml` | 推送 `v*` 标签 / 手动触发 | 自动交叉编译 Linux 静态 Rust 二进制包并发布 GitHub Release |
| `.github/workflows/ci.yml` | Push 到 `main` / Pull Request | Rust 代码格式、Clippy 静态检查、单元测试；Worker 类型检查与单元测试 |
| `.github/workflows/deploy-worker.yml` | 手动触发 (`workflow_dispatch`) | 使用 Wrangler 执行远端 D1 迁移并部署 Cloudflare Worker |

---

## 1. 自动构建并发布 Linux Rust 包 (`release.yml`)

```mermaid
flowchart LR
    Tag["git push tag v*<br/>或手动 workflow_dispatch"] --> X64["Build x86_64-unknown-linux-musl<br/>单测 + 静态编译 + tar.gz"]
    Tag --> ARM64["Build aarch64-unknown-linux-musl<br/>静态编译 + tar.gz"]
    X64 --> Pub["Publish GitHub Release<br/>汇总产物 + 生成 SHA256SUMS.txt"]
    ARM64 --> Pub
```

### 1.1 构建特性与产物说明

为了让 Linux 监控 Agent 尽可能小、零外部依赖、适配所有 Linux 发行版，发布流水线采用以下策略：

1. **纯静态 musl 编译**：同时交叉编译两个主流 Linux 架构：
   - `x86_64-unknown-linux-musl`（通用 Intel / AMD 64 位服务器）
   - `aarch64-unknown-linux-musl`（ARM64 服务器，如 AWS Graviton、树莓派 4/5、Oracle ARM）
2. **工具链配置**：使用 `taiki-e/setup-cross-toolchain-action@v1` 自动配置官方 musl 交叉编译工具链与链接器，支持内置的纯 Rust TLS（`ureq` + `rustls` + `ring`），无需在目标机器上安装 OpenSSL 或特定版本的 glibc。
3. **极致体积优化**：配合 `agent/Cargo.toml` 中的 `[profile.release]`：
   ```toml
   [profile.release]
   opt-level = "z"      # 体积优先优化
   lto = true           # 全局链接时优化
   codegen-units = 1    # 单编译单元进一步压缩体积
   panic = "abort"      # 移除 unwind 表
   strip = true         # 剥离调试符号
   ```
   最终单个静态二进制文件大小约 **1.3 MB ~ 2.0 MB**，运行时常驻内存仅约 **2~5 MB**。
4. **自动生成校验和与 Release 说明**：自动计算 `SHA256SUMS.txt`，并在 Release 正文中列出每个架构的压缩包、裸二进制文件与体积信息。

### 1.2 标准发版流程

1. 如有需要，更新 `agent/Cargo.toml` 中的 `version`（例如 `0.1.0` -> `0.2.0`），并提交代码：
   ```bash
   git add agent/Cargo.toml agent/Cargo.lock
   git commit -m "chore(agent): bump version to v0.2.0"
   git push origin main
   ```

2. 创建并推送版本 Tag（必须以 `v` 开头）：
   ```bash
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. 推送后，GitHub Actions 会自动触发 **Release Linux Rust Agent** 工作流：
   - 并行运行 `Build x86_64-unknown-linux-musl` 与 `Build aarch64-unknown-linux-musl`
   - 校验二进制为静态链接、打包 `.tar.gz`
   - `Publish GitHub Release` 任务汇总全部产物，生成 `SHA256SUMS.txt` 并创建对应版本的 GitHub Release

4. 发布完成后，在 GitHub 仓库的 **Releases** 页面会看到以下附件：
   - `linux-monitor-agent-x86_64-unknown-linux-musl.tar.gz`
   - `linux-monitor-agent-aarch64-unknown-linux-musl.tar.gz`
   - `linux-monitor-agent-x86_64-unknown-linux-musl`
   - `linux-monitor-agent-aarch64-unknown-linux-musl`
   - `SHA256SUMS.txt`

### 1.3 手动触发测试构建（不打 Tag）

如果想在正式发版前验证 Linux 交叉编译是否正常：
1. 打开 GitHub 仓库 -> **Actions** -> 选择 **Release Linux Rust Agent**。
2. 点击 **Run workflow**：
   - **tag 留空**：只编译并上传构建产物到本次 Workflow Run 的 Artifacts（保留 7 天），不会创建 Release。
   - **填入 tag（如 `v0.1.0-rc1`）**：编译并创建对应 tag 的 Release。

### 1.4 扩展更多 Linux 架构（如 32 位 ARM）

如需支持老旧树莓派等 `armv7` 设备，只需在 `.github/workflows/release.yml` 的 `matrix.include` 中追加一行即可：

```yaml
      matrix:
        include:
          - target: x86_64-unknown-linux-musl
          - target: aarch64-unknown-linux-musl
          - target: armv7-unknown-linux-musleabihf
```

### 1.5 权限检查

`release.yml` 已声明 `permissions: contents: write`。如果你的仓库或组织默认禁用了 `GITHUB_TOKEN` 写权限，请在：
**Settings -> Actions -> General -> Workflow permissions** 中确认允许读写权限（或保留 `permissions` 声明生效）。

---

## 2. 持续集成检查 (`ci.yml`)

每次向 `main` 分支推送代码或提交 Pull Request 时自动运行两个并行 Job：
- **Rust Agent**：执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --locked`、`cargo build --release --locked`
- **Cloudflare Worker**：执行 `npm ci`、`npm run typecheck`、`npm test`

使用 `Swatinem/rust-cache@v2` 与 `actions/setup-node` 内置缓存加速重复构建。

---

## 3. 可选：通过 GitHub Actions 自动部署 Worker (`deploy-worker.yml`)

如果你除了本地用 `wrangler` 部署外，还希望在 GitHub 上点一下按钮（或代码合并后）自动部署 Cloudflare Worker：

1. 在 Cloudflare Dashboard -> **My Profile -> API Tokens** 创建一个 Token，授予以下最小权限：
   - **Account -> Cloudflare Workers Scripts -> Edit**
   - **Account -> D1 -> Edit**
   - **Account -> Account Settings -> Read**
2. 在 GitHub 仓库的 **Settings -> Secrets and variables -> Actions** 中新增两个 Repository Secrets：
   - `CLOUDFLARE_API_TOKEN`：上述 API Token
   - `CLOUDFLARE_ACCOUNT_ID`：你的 Cloudflare Account ID（可在 Wrangler `npx wrangler whoami` 或 Cloudflare 控制台右侧边栏找到）
3. 前往 **Actions -> Deploy Cloudflare Worker -> Run workflow** 即可执行远端 D1 迁移与 `wrangler deploy`。

如需每次 `worker/` 目录变动合并到 `main` 时自动部署，可在 `.github/workflows/deploy-worker.yml` 的 `on:` 中补充：

```yaml
on:
  push:
    branches: [main]
    paths:
      - "worker/**"
  workflow_dispatch:
```
