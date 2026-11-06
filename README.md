<p align="center">
  <img src="src-tauri/icons/icon.png" width="80" height="80" alt="GoldPrice 图标" />
</p>

<h1 align="center">GoldPrice</h1>

<p align="center"><strong>把黄金行情、桌面浮窗和持仓记录放在一起。</strong></p>
<p align="center">一款基于 Tauri、Vue 和 Rust 的桌面黄金行情工具，可连接自行部署的数据服务。</p>

<p align="center">
  <a href="https://github.com/zargoai/GoldPriceBubble/actions/workflows/checks.yml"><img alt="Source checks" src="https://github.com/zargoai/GoldPriceBubble/actions/workflows/checks.yml/badge.svg?branch=main" /></a>
  <img alt="主要平台 Windows 10/11" src="https://img.shields.io/badge/Windows-10%20%2F%2011-2563eb" />
  <img alt="Tauri 2 and Vue 3" src="https://img.shields.io/badge/Tauri%202-Vue%203-0f766e" />
  <a href="LICENSE.txt"><img alt="Source available, proprietary license" src="https://img.shields.io/badge/license-source--available-64748b" /></a>
</p>

<p align="center">
  <a href="#功能">功能</a> · <a href="#本地体验">本地体验</a> · <a href="#自行部署">自行部署</a> · <a href="CONTRIBUTING.md">参与贡献</a> · <a href="SECURITY.md">安全</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/prices-dark.png" />
  <img src="docs/assets/prices-light.png" alt="GoldPrice 行情管理界面：品种选择、实时参考价与桌面展示设置" width="1360" />
</picture>

<p align="center"><sub>截图来自实际桌面程序，使用本机合成行情与匿名演示持仓；不代表实时价格或投资建议。</sub></p>

## 功能

| 场景 | 能做什么 |
| --- | --- |
| 看行情 | 黄金、白银、汇率等品种选择，SSE 更新、断线重连与连接状态 |
| 留在桌面 | 可调整行数、字号、主题与透明度的浮动气泡；Windows 任务栏展示 |
| 记持仓 | 多仓库、买卖及调整记录，净投入成本、参考估值和账面盈亏 |
| 看走势 | ECharts K 线、多时间范围、人民币/美元切换与独立实时参考报价 |
| 设提醒 | 本地价格提醒与独立提醒窗口 |
| 读背景 | 自选 API 和模型，区分行情事实、资讯背景与有来源的后续关注 |
| 管理数据 | 本地持久化、写入校验、备份与迁移；可选工单和签名更新 |

AI 为可选功能，不内置账号或密钥，不在浏览页面时自动付费调用。分析先给出程序计算的行情事实，再审核文字结论；取消或后段失败会保留已经核对的部分。录入时间不当作实际购买时间，不提供买卖、仓位或择时建议。详见 [AI 金市解读](docs/ai-market-review.md)。

<details>
<summary><strong>更多界面：持仓与走势</strong></summary>

### 持仓记录

<img src="docs/assets/warehouse-light.png" alt="匿名演示仓库、净投入成本和参考账面盈亏" width="1360" />

### K 线与参考行情

<img src="docs/assets/chart-light.png" alt="合成行情的 K 线、时间范围与报价展示" width="1360" />

</details>

## 本地体验

当前仓库发布的是源码，不附带可直接使用的托管行情服务、生产 API、更新公钥或账号。可以先用完全在本机运行的合成数据体验界面。

### 环境

- **主要验证平台：** Windows 10/11 x64，安装 WebView2 Runtime。
- **开发工具：** Node.js 22+、npm、Rust stable，以及 Visual Studio C++ 桌面开发工具和 Windows SDK。
- **其他平台：** macOS 构建说明见 [macos.md](docs/macos.md)，当前未完成完整平台验收；Windows 7 属于 [独立实验兼容构建](docs/windows7.md)，不是 Tauri 2 的官方支持范围。

```powershell
git clone https://github.com/zargoai/GoldPriceBubble.git
cd GoldPriceBubble
npm ci
Copy-Item src/config.demo.js src/config.js
```

在第一个终端启动合成数据服务：

```powershell
npm run demo
```

在第二个终端启动桌面程序：

```powershell
npm run dev
```

演示服务只监听 `127.0.0.1:18869`，提供合成报价和 K 线，不访问外部行情源，不创建或覆盖用户持仓，也不提供工单或 AI 服务。Linux/macOS 终端将 `Copy-Item` 换成 `cp`；桌面工具链仍需按各平台安装。

## 自行部署

复制 `src/config.example.js` 为本地 `src/config.js`，填写自己的服务地址：

| 配置 | 用途 |
| --- | --- |
| `SERVER_URL` | 行情服务的 `/fields` 与 `/stream` |
| `COS_CDN` | 自己的静态 K 线服务或 CDN，目录为 `kline/{usd,cny}/…` |
| `TICKET_SERVER_URL` | 可选工单服务，不需要时留空 |
| `COS_APK` | 为部署兼容保留的下载基础配置；不配置时留空 |

仓库不提供爬虫、行情采集程序、私有服务端或原部署 API。请自行选用具有相应授权的数据源，准备自己的适配服务与静态 K 线文件；通用接入步骤见 [数据接入指南](docs/data-sources.md)。本机演示服务仅生成合成数据，不抓取外部网站。

自动更新默认关闭。要分发自己的构建，请设置自己的 HTTPS 元数据、签名密钥和本地覆盖配置，参考 [构建与发布](docs/updater-release.md)。不会沿用原个人部署或自动上传任何文件。

## 开发与检查

```powershell
npm run frontend:build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
npm run check
npm test
npm run test:frontend
npm run audit:source
```

构建 Windows 安装包：

```powershell
npm run build:windows:x64
```

```text
src/                       Vue 界面、气泡、图表、持仓与可选 AI
src-tauri/src/             Rust 窗口、系统集成、模型与原子持久化
src-tauri/src/ai/          事实、证据、策略校验与分析运行控制
scripts/                   测试、演示、检查与构建脚本
docs/                      使用、设计与部署说明
```

## 参与贡献

上游维护单一 `main` 分支。欢迎通过 Issues 提交可复现的问题，或从 Fork 发起范围明确的 Pull Request。界面修改请附截图，数据与协议修改请说明兼容性和测试结果。

请先阅读 [贡献指南](CONTRIBUTING.md) 和 [仓库约定](AGENTS.md)。安全问题见 [SECURITY.md](SECURITY.md)，不要公开提交真实密钥、个人资料、用户持仓或完整私有日志。

## 数据与许可

持仓保存在本机；行情连接、可选工单和 AI 请求会访问用户配置的服务。Windows AI 密钥使用系统凭据管理器，其他平台当前仅保存在内存。行情、参考估值、资讯与 AI 输出仅供信息参考，不构成投资建议。

本版本按 [GoldPrice 专有许可](LICENSE.txt) 提供源码，尚未采用 OSI 开源许可；公开仓库不等于授予任意分发或商用权。第三方依赖及作品保留各自许可和归属，见 [第三方声明](THIRD_PARTY_NOTICES.txt)。
