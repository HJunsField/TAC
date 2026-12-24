# TAC Workbench

SSH, SFTP 및 Serial 작업을 하나의 데스크톱 작업 공간으로 통합하는 개인 프로젝트입니다. React/TypeScript, xterm.js, Tauri/Rust를 사용합니다.

**Windows 개발 미리보기 · v0.99 개발 체크포인트**
현재 앱 메타데이터는 0.63.0이며 개발용 식별자를 사용합니다. 설치 파일이나 완성된 릴리스가 아닌 소스 스냅샷입니다.

## 주요 설계
- SSH 연결 프로필, 탭 및 터미널 작업 공간.
- 탭 이동·교환, 최대 4×2 배치(가독성을 위한 화면 크기 제한), 비대칭 분할 및 독립 창 설계.
- SFTP 좌우 탐색·선택 및 전송 요청 UI. 일반 사용자 파일 선택과 전송은 현재 비활성입니다.
- Serial 설정 및 UI. 실제 장치 검증 예정.
- 다크/라이트 테마 및 로컬 설정.

## 개발 빌드
Windows의 Node/npm, Rust toolchain, MSVC/SDK 및 WebView2 준비가 필요합니다. 준비된 의존성 캐시를 쓰는 개발 환경에서:

```text
npm ci --offline --no-audit --no-fund
npm run build:release
cargo build --locked --offline --manifest-path src-tauri/Cargo.toml --bin tac-workbench
```

캐시가 없으면 필요한 개발 의존성을 먼저 준비하세요. 실제 사용자 데이터를 사용하는 앱 시작/설치 및 운영 적합성은 아직 검증되지 않았습니다. 기존 설치나 사용자 데이터를 덮어쓰지 마세요.

## Ubuntu 개발 검증 (2026-12-24)
Ubuntu 22.04 VMware 환경에서 프론트엔드와 Rust 개발 빌드가 성공했습니다. 렌더링 우회 설정에서 화면은 정상 표시되었으나 초기 UI 지연은 남아 있으며, 별도 실험 후보의 최적화 빌드는 실행 비교 대기 상태입니다. [Ubuntu 검증 결과와 제한](docs/UBUNTU-VERIFICATION-2026-12-24.md)

## 검증 상태
[개발 검증과 알려진 제한](docs/VERIFICATION.md) · [구성](docs/ARCHITECTURE.md) · [개발 변경 기록](docs/RELEASE-NOTES.md) · [의존성 및 권리](docs/DEPENDENCIES.md)

프로젝트 라이선스는 미지정입니다. 소스 공개가 별도의 이용·수정·재배포 허락을 의미하지 않습니다. 제3자 의존성에는 각자의 라이선스가 적용됩니다.
