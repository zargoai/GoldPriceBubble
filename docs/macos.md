# macOS 构建

默认入口已迁回 Tauri 2，使用系统 WKWebView，无需安装 WebView2。需要 macOS、Xcode Command Line Tools、Rust 和 Node.js；当前 Windows 环境无法生成或验证 .app / DMG，尚无可交付的已验证 Mac 安装包。

```sh
npm install
# 创建 src/config.js，保持与 config.example.js 相同的 ESM 导出
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm run build:macos          # Universal
npm run build:macos:arm64    # Apple Silicon
npm run build:macos:x64      # Intel
```

构建产物位于 src-tauri/target 对应 target/release/bundle。签名和公证使用 Tauri 的 Apple Developer 配置；Windows 更新通道没有 macOS 更新产物，不能将 Windows 安装器发布为 Mac 更新。

正式支持前须在 Mac 验证编译、五个页面、Retina 缩放、浮窗透明/拖动/跨屏、托盘、登录启动和离线恢复。Windows 专用任务栏在 Mac 上不可用。
