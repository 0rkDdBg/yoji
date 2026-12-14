<p align="center"><img src="app/src-tauri/icons/icon.png" width="128" height="128" alt=""></p>

<h1 align="center">yoji</h1>

<p align="center">English | <a href="README.zh-CN.md">中文</a></p>

An all-in-one desktop mail app for macOS and Windows. It manages multiple accounts (Gmail, Outlook, NetEase, QQ and others) with unified inbox, unread and sent views and cross-account search.

![The unified inbox with a message open](docs/screenshot.png)

## Install

macOS (Apple silicon), in Terminal:

```sh
curl -fsSLo /tmp/yoji.zip https://github.com/0rkDdBg/yoji/releases/latest/download/yoji-macos-arm64.zip
ditto -xk /tmp/yoji.zip /Applications && open /Applications/yoji.app
```

Windows (x64): download [yoji-windows-x64.exe](https://github.com/0rkDdBg/yoji/releases/latest/download/yoji-windows-x64.exe) and run it.

The builds are not code-signed. Installing from Terminal keeps macOS from blocking the app. On Windows, choose "More info", then "Run anyway" the first time.

Release files have build provenance attestations. To check that a file was built from this repository by GitHub Actions, install the [GitHub CLI](https://cli.github.com) and run `gh attestation verify <file> -R 0rkDdBg/yoji`. You can also [build it yourself](#build).

## Build

Install [Rust](https://rustup.rs) and [Node.js](https://nodejs.org) 22, then:

```sh
git clone https://github.com/0rkDdBg/yoji
cd yoji/app/ui
npm ci
npx vite build
cd ../..
cargo build --release -p yoji-app -p yoji-cli --features yoji-app/custom-protocol
```

Then:

- macOS: run `sh scripts/mac-bundle.sh` and move `target/yoji.app` to Applications.
- Windows: run `target\release\yoji.exe`.
