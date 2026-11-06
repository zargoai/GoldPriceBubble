# 迁回 Tauri 2

默认客户端恢复为 Tauri 2 + Vue/TDesign。管理窗口沿用 GPUI 版的五页结构、配色、导航宽度和字体层级，保留 ECharts 图表。任务栏继续复用 Win32/GDI 渲染器；托盘和窗口生命周期使用 Tauri 2 API。

## 运行

```powershell
npm install
Copy-Item src/config.example.js src/config.js # 已有本地配置时不要覆盖
npm run dev
npm run check
npm test
npm run frontend:build
npm run build:release:windows:x64
```

Windows 正式目标为 Windows 10/11 x64，需要 WebView2。安装器按需安装运行时。Tauri 2 上游不承诺 Windows 7 支持；本仓库提供独立的 Win7 SP1 x64 实验兼容包，见 [windows7.md](windows7.md)，历史 GPUI 实验客户端不恢复。macOS 使用系统 WKWebView，命令见 docs/macos.md，目前未完成 macOS 构建及实机验证。

## 数据安全

公开版使用独立应用标识 `io.github.goldprice.desktop`，不会自动读取旧个人部署的数据目录。旧用户应先导出备份，再通过公开版导入；不要删除旧目录。对公开版自身数据目录的首次读取顺序：

1. 已迁回的 tauri-state.json。
2. GPUI 的 gpui-state.json。
3. 历史 gpui-migration.json。
4. 当前 WebView 的 localStorage 快照。

读取和写入前验证版本、仓库 ID、数量及成本。损坏数据会阻止启动，不会用空仓库覆盖。仓库买卖、调整、重命名、删除先由 Rust 验证并原子写盘，成功后更新界面缓存。保留净投资成本口径（卖出回款冲减成本，可为负，清仓归零），保留历史记录。

每次保存备份到 tauri-state.previous.json，再以同目录临时文件原子替换 tauri-state.json。原 GPUI 数据和旧 WebView 数据不删除；重置当前客户端也保留迁移源。localStorage 仅作渲染缓存，启动时以 Rust 文件为准。导入备份先验证及提交，再应用设置。

GOLDPRICE_DATA_DIR 可指定隔离测试数据目录。浮窗位置优先使用 bubble-position.json，否则读取迁移数据的物理位置并限制在当前工作区。独立位置文件继续保留。

## 运行和更新

行情连接在 Rust 后台执行，管理窗口隐藏时继续向浮窗与任务栏发送快照。前端保持有界 SSE 队列和批次处理；DOM 按帧批量装饰，避免逐行情全量遍历。断网使用既有退避重连与故障状态。

Windows 登录启动直接使用 HKCU Run，正确引用程序路径，带 --background，不调用 cmd、PowerShell 或诊断子进程。系统启动管理器禁用状态受尊重。macOS 使用 LaunchAgent，但尚待实机验收。

更新使用 Tauri 2 官方插件，保留稳定端点、原签名公钥和 v1Compatible 更新包格式；不发布生产元数据。签名发布前应在隔离机器验证旧版本升级、更新说明滚动、关闭弹窗后的绿色提示和安装后数据。

## 回退

原 GPUI 客户端源码和构建入口已移除；仍保留已有数据的导入兼容。请从 Tauri 导出数据备份，勿覆盖或删除唯一原始文件。

## 验证边界

Windows 本地验证包括 Rust 测试、前端构建、Tauri 桌面启动、真实行情与图表、五页面宽窄窗口布局和迁移测试。macOS、安装器升级、系统重启与多显示器实机流程仍需发布前验收；开发启动不等于发布包已验收。

本次 Windows 本地结果：36 个 Rust 测试通过；cargo check、格式检查和前端生产构建通过。真实桌面中检查了 1200×800 / 800×560 五页及深浅主题，未出现页面横向溢出；行情与 ECharts 数据加载、任务栏显示成功。通过界面建仓与卖出后核对负成本与交易历史，重启后数据一致。测试在隔离数据目录执行。

## 开机启动排查

启动项必须指向内置前端页面的独立程序，不能指向 npm run dev 生成的 target/debug 程序。开发版依赖 Vite，Windows 登录时没有 Vite 会导致空白；旧开发版还是控制台子系统，会弹出命令行。

现在所有 Windows 主程序使用 GUI 子系统；开发模式禁止启用自启动，允许关闭旧启动项。独立版启动时刷新已经启用的启动路径，保留系统启动管理器禁用状态。设置失败会恢复复选框并显示原因。单实例收到 --background 不会抢占主窗口，手动启动会恢复窗口。后台启动默认驻留浮窗/托盘，主界面由托盘或再次运行程序呼出。

本地可用 node node_modules/@tauri-apps/cli/tauri.js build --no-bundle 生成独立程序 src-tauri/target/release/goldprice.exe，不需要启动 Vite；正式分发仍使用签名安装器。移动独立程序后需再次运行以刷新已经启用的启动路径。

开机启动修复验证：独立 release 构建通过，PE 子系统为 Windows GUI（2）。关闭本地 5173 页面服务后，独立程序仍能渲染管理页面与 14 项行情；按 --background 启动管理窗口隐藏、浮窗可用；再次手动运行恢复已有管理窗口，重复后台启动不抢占窗口。进程子项仅发现 WebView2，没有 cmd/PowerShell。已修正本机 Run 启动路径。此为登录命令模拟验证，未重启操作系统。
