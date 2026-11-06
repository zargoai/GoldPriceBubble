# 构建与自行发布

公开源码默认关闭自动更新，不携带生产更新地址、签名公钥或安装包。普通本地构建不会访问原部署环境，不会上传任何文件。

## 本地安装包

完成 README 中的工具链和本地配置后：

```powershell
npm run build:windows:x64
```

产物位于 `src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/`。生成的安装包和运行时不提交 Git。

## 可选签名更新

仅在拥有自己的 HTTPS 元数据托管、包下载地址和签名密钥后启用：

1. 运行 `npm run updater:keygen` 创建自己的密钥对，妥善离线保存私钥。
2. 复制 `src-tauri/tauri.updater.example.json` 为 `src-tauri/tauri.updater.local.json`。
3. 将示例端点和公钥占位符替换为自己的配置；添加 `bundle.createUpdaterArtifacts: "v1Compatible"`。
4. 设置签名环境变量，通过本地覆盖配置构建。

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = '<path-to-private-key>'
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '<private-key-password>'
node scripts/tauri-release.js --target x86_64-pc-windows-msvc --bundles nsis --config src-tauri/tauri.updater.local.json
```

公开模板不能直接用于签名。不要复用其他部署的签名公钥；私钥、公钥绑定和发布地址由部署者自行管理。更换签名密钥的独立构建不能自动升级不兼容的旧部署。

## 元数据与产物

- 安装包：`GoldPrice_{version}_x64-setup.exe`
- Updater 包：`GoldPrice_{version}_x64-setup.nsis.zip`
- 签名：`GoldPrice_{version}_x64-setup.nsis.zip.sig`

先上传包，再发布元数据。`platforms.windows-x86_64.url` 指向 zip，`signature` 必须是 `.sig` 文件的完整文本，不是签名下载链接。参考 [元数据模板](updater-latest.example.json)。更新说明只来自元数据中的 `notes`，不引入独立公告接口。

Windows 7 实验构建见 [windows7.md](windows7.md)。为其配置单独通道和专用包，不能把普通 Windows 包作为 Win7 更新。兼容包校验目标、版本、HTTPS URL 和文件名；包内容仍由部署者自己的 updater 公钥验签。

公开版应用标识为 `io.github.goldprice.desktop`。它与旧个人部署分离；旧数据请通过备份导出/导入迁移，不删除旧目录。发布前测试启动、数据迁移、更新取消、签名失败和安装后的恢复。
