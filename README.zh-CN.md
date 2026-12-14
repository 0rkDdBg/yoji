<p align="center"><img src="app/src-tauri/icons/icon.png" width="128" height="128" alt=""></p>

<h1 align="center">yoji</h1>

<p align="center"><a href="README.md">English</a> | 中文</p>

All-in-one 的 macOS 和 Windows 桌面邮件应用。可同时管理 Gmail、Outlook、网易、QQ 等多个邮箱账号，提供统一的收件箱、未读和已发送视图，并支持跨账号搜索。

![统一收件箱，打开了一封邮件](docs/screenshot.png)

## 安装

macOS（Apple 芯片），在终端里运行：

```sh
curl -fsSLo /tmp/yoji.zip https://github.com/0rkDdBg/yoji/releases/latest/download/yoji-macos-arm64.zip
ditto -xk /tmp/yoji.zip /Applications && open /Applications/yoji.app
```

Windows（x64）：下载 [yoji-windows-x64.exe](https://github.com/0rkDdBg/yoji/releases/latest/download/yoji-windows-x64.exe) 后直接运行。

安装包没有代码签名。用终端安装，macOS 就不会拦截。Windows 第一次运行时会弹出提示，点“更多信息”，再点“仍要运行”。

发布的文件都附有构建来源证明。要确认某个文件是由本仓库在 GitHub Actions 上构建的，可以安装 [GitHub CLI](https://cli.github.com)，然后运行 `gh attestation verify <文件> -R 0rkDdBg/yoji`。也可以[自行构建](#构建)。

## 构建

先安装 [Rust](https://rustup.rs) 和 [Node.js](https://nodejs.org) 22，然后运行：

```sh
git clone https://github.com/0rkDdBg/yoji
cd yoji/app/ui
npm ci
npx vite build
cd ../..
cargo build --release -p yoji-app -p yoji-cli --features yoji-app/custom-protocol
```

接着：

- macOS：运行 `sh scripts/mac-bundle.sh`，把 `target/yoji.app` 移到“应用程序”文件夹。
- Windows：运行 `target\release\yoji.exe`。
