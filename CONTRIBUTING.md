# Contributing

感谢帮助改进 GoldPrice。提交修改前，请先阅读 [README](README.md)、[仓库约定](AGENTS.md) 和 [许可](LICENSE.txt)。当前许可不是 MIT；本项目尚未采用 OSI 开源许可，提交反馈不改变已有许可边界。

## 反馈问题

在 Issues 中说明版本、操作系统、复现步骤、预期与实际表现。日志请只提供必要片段，并删去地址、邮箱、安装标识、仓库数据、提示内容和密钥。涉及凭据泄漏请按 [安全说明](SECURITY.md) 处理。

## 提交修改

上游只维护 `main`。Fork 仓库，在自己的副本中开发，再向 `main` 发起 Pull Request。先讨论范围较大的行为或数据模型变更；界面修改附深浅主题截图，数据变更说明迁移和回退方式。

1. 使用 Node.js 22+、Rust stable 和对应平台工具链。
2. 运行 `npm ci`，复制 `src/config.example.js` 为被忽略的 `src/config.js`。
3. 配置自己的本地服务。不要提交真实部署地址、账户、个人文件或运行数据。
4. 执行下面的检查，在 PR 中注明结果与未验证平台。

```powershell
npm run frontend:build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
npm run check
npm test
node --test scripts/tests/*.test.mjs
python scripts/check-public-source.py
```

采集程序、私有服务实现和真实 API 不属于公开仓库范围，请仅提交通用客户端适配与脱敏示例。桌面修改还应通过 `npm run dev` 验证相关流程。AI 测试使用本机模拟接口，不依赖真实付费服务；截图使用演示数据。

## 评审重点

- 不改变净投入成本模型，不因显示调整改写历史。
- 价格、单位、时间范围与证据身份明确，失败和取消保留合格结果。
- 网络、持久化和 UI 职责分离，输入有界且经过校验。
- 用户密钥留在凭据存储中，日志和复制内容符合各自隐私边界。
- 不引入生产服务或自动上传、发布行为。

提交说明应解释问题、最终行为和验证方式。保留真实第三方归属和许可证，不添加自动生成的联合作者标记。
