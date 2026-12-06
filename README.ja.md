# TinyPlayer

[English](README.en.md) | [简体中文](README.md) | [繁體中文](README.zh-TW.md) | 日本語 | [한국어](README.ko.md) | [Español](README.es.md) | [Deutsch](README.de.md) | [Français](README.fr.md)

Windows と macOS に対応したローカル動画プレーヤー兼個人メディアライブラリです。Rust + egui（OpenGL）+ libmpv で作られており、速く、安定していて、軽いことを目指しています。

アプリの表示言語は現在、中国語（簡体字）と英語のみです。

## 主な機能

- **再生**：libmpv エンジンとハードウェアデコード、再生速度の変更、コマ送り、A-B リピート、チャプターとブックマーク、シークバーのプレビュー、続きから再生、スリープタイマー
- **映像と音声**：アスペクト比、黒帯のクロップ、回転・反転、色調整、画質向上、HDR トーンマッピング、フレーム補間；音声トラック、チャンネル、遅延、10 バンドイコライザー、音量の正規化、出力デバイスごとの音量記憶
- **字幕**：自動読み込み、デュアル字幕、サイズ・位置・フォント・色・縁取り、遅延
- **ウィンドウ**：フルスクリーン、枠なし再生、ピクチャーインピクチャー、最前面表示、ウィンドウ配置の記憶、複数ウィンドウ
- **マルチビュー**：1 つのウィンドウで最大 4 本の動画を同時再生。レイアウトは自由に分割でき、連動させることも、選択中の動画の音だけを聞くこともできます
- **VR パノラマ**：通常の画面で 180° / 360° 動画を視聴
- **ライブラリ**：フォルダのスキャンとサムネイル、タグ、お気に入り、コレクション、よく再生する動画、検索、名前の変更、ディスクをまたぐ移動、重複候補のチェック、ライブラリのパスワード、ごみ箱（削除は取り消し可能、ワンクリックで復元・空にする）
- **視聴統計**：1 日にどれだけ見たか、どの時間帯によく見るか。記録するのは時間と時間帯だけで、何を見たかは記録しません
- **その他**：単一インスタンス、ファイルの関連付け（Windows インストーラー版）、システムのメディアキー、再生中のスリープ防止、アプリ内アップデート、プライベートモード、ダーク/ライトテーマ

## ダウンロード

[Releases](https://github.com/calabli/TinyPlayer/releases) からダウンロードしてください：

- Windows x64：`-setup.exe`（インストーラー版、管理者権限は不要）または `.zip`（ポータブル版）
- macOS（Apple シリコン）：`.dmg`。開いて TinyPlayer を「アプリケーション」にドラッグします

パッケージは有料の証明書で署名されていないため、初回起動時に Windows SmartScreen や macOS にブロックされることがあります。macOS では一度開いてから、「システム設定 → プライバシーとセキュリティ」で「このまま開く」をクリックしてください。

## ドキュメント

詳しいドキュメントは中国語（簡体字）のみです：

| ドキュメント | 内容 |
|---|---|
| [製品ドキュメント](docs/product.md) | 製品の位置付け、すべての機能とルール、ショートカット、設定リファレンス、パフォーマンス、プライバシー、既知の制限、今後の方向性 |
| [技術ドキュメント](docs/architecture.md) | アーキテクチャ、モジュール一覧、描画パイプライン、マルチビュー、データ保存、システム連携、アップデートの仕組み、ビルドとリリース、トラブルシューティング、開発の決まりごと |
| [変更履歴](CHANGELOG.en.md) | 各バージョンの変更点（英語） |
| [サードパーティのライセンス](THIRD_PARTY.en.md) | libmpv などのライセンス（配布前にお読みください。英語） |

## ビルドと実行

```bash
cargo run --release -- "D:/path/to/video.mp4"
```

ビルドスクリプトは `third_party/mpv/<platform>/` にある libmpv を実行ファイルの隣にコピーします：

| プラットフォーム | 必要なファイル |
|---|---|
| Windows | `third_party/mpv/windows/libmpv-2.dll`（[shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases) の `mpv-dev-x86_64` パッケージから） |
| macOS | `third_party/mpv/macos/libmpv.2.dylib`（`brew install mpv` の後に Homebrew のフォルダからコピーし、依存ライブラリも一緒に同梱します） |

libmpv はサイズが大きいため、git にはコミットしていません。

## パッケージ作成

| プラットフォーム | コマンド | 出力 |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` | `dist\TinyPlayer-<version>-windows-x64.zip`（ポータブル版。展開してそのまま使えます。約 48MB）。[Inno Setup](https://jrsoftware.org/isinfo.php) がインストールされていれば、管理者権限不要の `-setup.exe` インストーラーも作成します |
| macOS | `scripts/package-macos.sh`（`brew install mpv dylibbundler` と Xcode コマンドラインツールが必要） | `dist/TinyPlayer.app` と `dist/TinyPlayer-<version>-macos-<arch>.dmg`（約 32MB。開いて TinyPlayer を「アプリケーション」にドラッグすればインストール完了）。`SIGN_IDENTITY` と `NOTARY_PROFILE` を設定すると署名と公証を行います |

パッケージが動作する最低 macOS バージョンは同梱するライブラリで決まり、スクリプトが `Info.plist` に書き込みます。Homebrew の libmpv を使う場合、通常はビルドしたマシンのシステムバージョンになります。

macOS スクリプトはデフォルトではアドホック署名のみで、自分の Mac ではそのまま動きます。他の人に渡すと、初回起動時にブロックされます。一度開いてから「システム設定 → プライバシーとセキュリティ」で「このまま開く」をクリックしてもらってください。Developer ID で署名して公証したパッケージはブロックされません。パッケージはビルドしたマシンのアーキテクチャでのみ動作します。スクリプトは最後にパッケージ内のすべてのライブラリを読み込み、読み込めないものや Homebrew に依存したままのものがあればエラーにします。

`v*` タグをプッシュするか、ワークフローを手動で実行すると、GitHub Actions が Windows x64 と macOS（Apple シリコン）のパッケージをビルドします。パッケージは Actions ページの実行結果からダウンロードできます。タグの場合は、同梱するサードパーティライブラリのソースコードとともに Releases にも公開されます。どのパッケージも有料の証明書で署名されていないため、初回起動時に Windows SmartScreen や macOS にブロックされることがあります。

配布する前に、[THIRD_PARTY.en.md](THIRD_PARTY.en.md) にある libmpv のライセンス（GPL / LGPL）についての説明をお読みください。

## ライセンス

Copyright (C) 2026 calabli

TinyPlayer は [GNU 一般公衆利用許諾書 バージョン 3 またはそれ以降](LICENSE)（GPL-3.0-or-later）の下で、無保証で公開されています。サードパーティのライセンスは [THIRD_PARTY.en.md](THIRD_PARTY.en.md) を参照してください。
