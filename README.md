# 群聊摘要（tg-digest）

一个只给自己用的 Windows 桌面小工具：用自己的 Telegram 账号同步选中的群聊，过滤掉水消息，交给本机的 Hermes Agent 总结，每天定时推送到 Telegram。

## 功能

- 登录：填一次 api_id / api_hash，扫码或手机号登录（支持两步验证），之后自动登录
- 群组：勾选要总结的群，后台每 3 分钟同步一次，断网后联网自动补齐
- 过滤：规则去掉机器人、“哈哈/666/收到”、纯表情、刷屏、屏蔽词和屏蔽发言人
- 总结：调用本机 Hermes（只开放联网搜索工具），消息多时自动分段再合并
- 推送：每天定时（默认 17:00）通过 Hermes 配置好的 Telegram 机器人推送，错过会补发；随时可“立即总结”
- 常驻托盘、开机自启、只运行一个实例；关闭窗口后后台约 27 MB 内存

## 数据存放

账号凭证、登录状态、群消息和摘要都只保存在本机 `%APPDATA%\app.tgdigest.desktop\`，
登录信息用 Windows DPAPI 加密。这些文件不在项目目录里，也不会进入仓库。

## 开发

- 技术栈：Tauri 2（Rust）+ SvelteKit（Svelte 5）
- 开发运行：`npm install` 后 `npm run tauri dev`
- 打包安装程序：`npm run tauri build`，产物在 `src-tauri/target/release/bundle/nsis/`
- 测试：在 `src-tauri` 目录运行 `cargo test`
