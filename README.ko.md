# TinyPlayer

[English](README.en.md) | [简体中文](README.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md) | 한국어 | [Español](README.es.md) | [Deutsch](README.de.md) | [Français](README.fr.md)

Windows와 macOS에서 쓰는 로컬 동영상 플레이어이자 개인 미디어 라이브러리입니다. Rust + egui(OpenGL) + libmpv로 만들었으며, 빠르고 안정적이며 가벼운 것을 목표로 합니다.

앱 화면 언어는 현재 중국어(간체)와 영어만 지원합니다.

## 주요 기능

- **재생**: libmpv 엔진과 하드웨어 디코딩, 재생 속도 조절, 프레임 단위 이동, A-B 반복, 챕터와 북마크, 진행 바 미리보기, 이어서 보기, 취침 타이머
- **화면과 소리**: 화면 비율, 검은 여백 자르기, 회전·뒤집기, 색상, 화질 향상, HDR 톤 매핑, 프레임 보간; 오디오 트랙, 채널, 지연, 10밴드 이퀄라이저, 음량 평준화, 출력 장치별 음량 기억
- **자막**: 자동 불러오기, 이중 자막, 크기·위치·글꼴·색상·테두리, 지연
- **창**: 전체 화면, 테두리 없는 재생, PIP(화면 속 화면), 항상 위, 창 배치 기억, 여러 창
- **멀티뷰**: 한 창에서 최대 4개의 동영상을 동시에 재생. 레이아웃을 자유롭게 나눌 수 있고, 연동하거나 선택한 동영상의 소리만 들을 수 있습니다
- **VR 파노라마**: 일반 화면에서 180° / 360° 동영상 감상
- **라이브러리**: 폴더 검색과 썸네일, 태그, 즐겨찾기, 컬렉션, 많이 재생한 동영상, 검색, 이름 바꾸기, 디스크 간 이동, 중복 의심 항목 확인, 라이브러리 비밀번호, 휴지통(삭제 실행 취소, 한 번에 복원 또는 비우기)
- **시청 통계**: 하루에 얼마나 봤는지, 주로 어느 시간대에 보는지. 시간과 시간대만 기록하고 무엇을 봤는지는 기록하지 않습니다
- **기타**: 단일 인스턴스, 파일 연결(Windows 설치판), 시스템 미디어 키, 재생 중 절전 방지, 앱 내 업데이트, 비공개 모드, 다크/라이트 테마

## 다운로드

[Releases](https://github.com/calabli/TinyPlayer/releases)에서 내려받으세요:

- Windows x64: `-setup.exe`(설치판, 관리자 권한 불필요) 또는 `.zip`(포터블판)
- macOS(Apple 실리콘): `.dmg`. 연 다음 TinyPlayer를 '응용 프로그램'으로 끌어다 놓으세요

설치 파일은 유료 인증서로 서명되지 않았기 때문에, 처음 열 때 Windows SmartScreen이나 macOS가 차단할 수 있습니다. macOS에서는 한 번 연 다음 '시스템 설정 → 개인정보 보호 및 보안'에서 '그래도 열기'를 클릭하세요.

## 문서

자세한 문서는 중국어(간체)로만 제공됩니다:

| 문서 | 내용 |
|---|---|
| [제품 문서](docs/product.md) | 제품 소개, 모든 기능과 규칙, 단축키, 설정 안내, 성능, 개인정보, 알려진 제한, 향후 계획 |
| [기술 문서](docs/architecture.md) | 아키텍처, 모듈 지도, 렌더링 파이프라인, 멀티뷰, 데이터 저장, 시스템 연동, 업데이트 방식, 빌드와 배포, 문제 해결, 개발 규칙 |
| [변경 기록](CHANGELOG.en.md) | 버전별 변경 사항(영어) |
| [서드파티 라이선스](THIRD_PARTY.en.md) | libmpv 등 구성 요소의 라이선스(배포 전에 읽어 주세요, 영어) |

## 빌드와 실행

```bash
cargo run --release -- "D:/path/to/video.mp4"
```

빌드 스크립트는 `third_party/mpv/<platform>/`에 있는 libmpv를 실행 파일 옆에 복사합니다:

| 플랫폼 | 필요한 파일 |
|---|---|
| Windows | `third_party/mpv/windows/libmpv-2.dll`([shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases)의 `mpv-dev-x86_64` 패키지) |
| macOS | `third_party/mpv/macos/libmpv.2.dylib`(`brew install mpv` 후 Homebrew 폴더에서 복사하고, 의존 라이브러리도 함께 포함) |

libmpv는 용량이 커서 git에 커밋하지 않았습니다.

## 패키징

| 플랫폼 | 명령 | 결과물 |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` | `dist\TinyPlayer-<version>-windows-x64.zip`(포터블판, 압축을 풀면 바로 사용, 약 48MB). [Inno Setup](https://jrsoftware.org/isinfo.php)이 설치되어 있으면 관리자 권한이 필요 없는 `-setup.exe` 설치 프로그램도 만듭니다 |
| macOS | `scripts/package-macos.sh`(`brew install mpv dylibbundler`와 Xcode 명령줄 도구 필요) | `dist/TinyPlayer.app`과 `dist/TinyPlayer-<version>-macos-<arch>.dmg`(약 32MB, 연 다음 TinyPlayer를 '응용 프로그램'으로 끌어다 놓으면 설치 완료). `SIGN_IDENTITY`와 `NOTARY_PROFILE`을 설정하면 서명과 공증을 합니다 |

패키지가 실행되는 최소 macOS 버전은 포함된 라이브러리에 따라 정해지며, 스크립트가 `Info.plist`에 기록합니다. Homebrew의 libmpv를 쓰면 보통 빌드한 컴퓨터의 시스템 버전과 같습니다.

macOS 스크립트는 기본적으로 임시(ad hoc) 서명만 하므로 자신의 Mac에서는 바로 실행됩니다. 다른 사람에게 보내면 처음 열 때 차단되므로, 한 번 연 다음 '시스템 설정 → 개인정보 보호 및 보안'에서 '그래도 열기'를 클릭해야 합니다. Developer ID로 서명하고 공증한 패키지는 차단되지 않습니다. 패키지는 빌드한 컴퓨터의 아키텍처에서만 실행됩니다. 스크립트는 마지막에 패키지 안의 모든 라이브러리를 불러 보고, 불러오지 못하거나 아직 Homebrew에 의존하는 라이브러리가 있으면 실패합니다.

`v*` 태그를 푸시하거나 워크플로를 직접 실행하면 GitHub Actions가 Windows x64와 macOS(Apple 실리콘) 패키지를 빌드하며, Actions 페이지의 실행 기록에서 내려받을 수 있습니다. 태그를 푸시하면 포함된 서드파티 라이브러리의 소스 코드와 함께 Releases에도 게시됩니다. 패키지는 모두 유료 인증서로 서명되지 않았기 때문에, 처음 열 때 Windows SmartScreen이나 macOS가 차단할 수 있습니다.

배포하기 전에 [THIRD_PARTY.en.md](THIRD_PARTY.en.md)에 있는 libmpv 라이선스(GPL / LGPL) 설명을 읽어 주세요.

## 라이선스

Copyright (C) 2026 calabli

TinyPlayer는 [GNU 일반 공중 사용 허가서 버전 3 이상](LICENSE)(GPL-3.0-or-later)으로 배포되며, 어떠한 보증도 하지 않습니다. 서드파티 라이선스는 [THIRD_PARTY.en.md](THIRD_PARTY.en.md)를 참고하세요.
