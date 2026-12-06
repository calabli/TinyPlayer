# TinyPlayer

[English](README.en.md) | [简体中文](README.md) | 繁體中文 | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Deutsch](README.de.md) | [Français](README.fr.md)

跨平台（Windows / macOS）本機影片播放器和個人媒體庫。Rust + egui（OpenGL）+ libmpv，目標是快、穩、佔用小。

介面語言目前只有簡體中文和英文。

## 主要功能

- **播放**：libmpv 核心與硬體解碼，倍速、逐格、A-B 循環、章節和書籤、進度條畫面預覽、續播、睡眠定時
- **畫面與聲音**：畫面比例、裁切黑邊、旋轉翻轉、色彩、畫質增強、HDR 色調對應、補幀；音軌、聲道、延遲、10 段等化器、音量標準化、依輸出裝置記住音量
- **字幕**：自動載入、雙字幕、大小位置字型顏色外框、延遲
- **視窗**：全螢幕、無邊框播放、子母畫面、視窗置頂、記住視窗配置、多開視窗
- **多畫面同播**：一個視窗最多同時播放 4 部影片，配置可自由分割，可連動或只聽選取的那部
- **VR 全景**：在一般螢幕上觀看 180° / 360° 影片
- **媒體庫**：資料夾掃描與縮圖、標籤、我的最愛、集合、最常播放、搜尋、重新命名、跨磁碟搬移、可能重複檢查、媒體庫密碼、資源回收筒（刪除可復原、一鍵還原或清空）
- **觀看統計**：每天看了多久、常在什麼時段看；只記錄時長和時段，不記錄看了什麼
- **其他**：單一執行個體、檔案關聯（Windows 安裝版）、系統媒體鍵、播放時防止休眠、應用程式內更新、隱私模式、深色/淺色主題

## 下載

到 [Releases](https://github.com/calabli/TinyPlayer/releases) 下載：

- Windows x64：`-setup.exe`（安裝版，不需要系統管理員權限）或 `.zip`（免安裝版）
- macOS（Apple 晶片）：`.dmg`，開啟後把 TinyPlayer 拖到「應用程式」

安裝檔沒有付費簽章，第一次開啟時 Windows SmartScreen 或 macOS 可能會攔截。在 macOS 上先開啟一次，再到「系統設定 → 隱私權與安全性」點「強制打開」。

## 文件

詳細文件只有簡體中文版：

| 文件 | 內容 |
|---|---|
| [產品文件](docs/product.md) | 產品定位、全部功能和規則、快捷鍵、設定參考、效能、隱私、已知限制、後續方向 |
| [技術文件](docs/architecture.md) | 架構、模組地圖、算繪管線、多畫面、資料儲存、系統整合、更新機制、建置發布、疑難排解、開發慣例 |
| [更新記錄](CHANGELOG.md) | 各版本的變化 |
| [第三方授權](THIRD_PARTY.md) | libmpv 等元件的授權（散布前請閱讀） |

## 建置與執行

```bash
cargo run --release -- "D:/path/to/video.mp4"
```

建置指令碼會把 `third_party/mpv/<平台>/` 下的 libmpv 複製到執行檔旁邊：

| 平台 | 需要的檔案 |
|---|---|
| Windows | `third_party/mpv/windows/libmpv-2.dll`（來自 [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases) 的 `mpv-dev-x86_64` 套件） |
| macOS | `third_party/mpv/macos/libmpv.2.dylib`（可在 `brew install mpv` 後從 Homebrew 目錄複製，並一起打包相依函式庫） |

libmpv 檔案較大，沒有提交到 git。

## 打包

| 平台 | 指令 | 產出 |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` | `dist\TinyPlayer-<版本>-windows-x64.zip`（免安裝版，解壓縮即可使用，約 48MB）；裝有 [Inno Setup](https://jrsoftware.org/isinfo.php) 時還會產生 `-setup.exe` 安裝程式（不需要系統管理員權限） |
| macOS | `scripts/package-macos.sh`（需要 `brew install mpv dylibbundler` 和 Xcode 命令列工具） | `dist/TinyPlayer.app` 和 `dist/TinyPlayer-<版本>-macos-<架構>.dmg`（約 32MB，開啟後把 TinyPlayer 拖到「應用程式」即可安裝）；設定 `SIGN_IDENTITY`、`NOTARY_PROFILE` 可簽章並公證 |

安裝檔要求的最低 macOS 版本由打包時的相依函式庫決定，指令碼會自動寫入 `Info.plist`：用 Homebrew 的 libmpv 打包時，通常等於打包機器的系統版本。

macOS 指令碼預設只做臨時簽章，在本機可直接執行。傳給別人的話，對方第一次開啟時系統會攔截，要先開啟一次，再到「系統設定 → 隱私權與安全性」點「強制打開」；用 Developer ID 簽章並公證後散布就不會被攔截。安裝檔只支援打包機器的架構。指令碼最後會逐一載入套件內的函式庫，有函式庫載入失敗或仍相依 Homebrew 時直接報錯。

推送 `v*` 標籤或手動執行工作流程時，GitHub Actions 會編譯 Windows x64 和 macOS（Apple 晶片）安裝檔，可在 Actions 頁面的建置記錄裡下載。推送標籤時還會發布到 Releases，並附上所含第三方函式庫的原始碼。安裝檔都沒有付費簽章，第一次開啟時 Windows SmartScreen 或 macOS 可能會攔截。

散布前請閱讀 [THIRD_PARTY.md](THIRD_PARTY.md) 中關於 libmpv 授權（GPL / LGPL）的說明。

## 授權條款

Copyright (C) 2026 calabli

TinyPlayer 以 [GNU 通用公共授權條款第 3 版或更新版本](LICENSE)（GPL-3.0-or-later）發布，不提供任何擔保。第三方元件的授權見 [THIRD_PARTY.md](THIRD_PARTY.md)。
