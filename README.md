# housekeeper

macOS(Apple Silicon `arm64`)에서 디스크 공간을 차지하는 대용량 리프 디렉토리(Leaf Directory)를 초고속으로 탐색하고, `Space` 다중 선택 또는 MCP(Model Context Protocol)를 통해 안전하게 정리하는 초경량 Rust CLI / 인터랙티브 TUI 유틸리티다.

설계 배경 및 아키텍처 상세는 [docs/PRD.md](docs/PRD.md)에 정리되어 있다.

## 개요 및 성능 요약

- **단일 패스 병렬 탐색(Single-Pass Parallel Traversal)**: macOS `getattrlistbulk(2)`(64 KB 재사용 버퍼)와 `crossbeam-deque` 워커 풀(4~8개)을 사용하며, `ENOTSUP` 볼륨(exFAT, SMB, NFS 등)에서는 POSIX `read_dir` + `lstat` 폴백으로 자동 전환한다.
- **APFS 정확성**: `ATTR_FILE_ALLOCSIZE` 기준 집계, iCloud Dataless(`SF_DATALESS`) 비접근 제외, `link_count > 1` 한정 하드 링크 중복 제거, `O_NOFOLLOW` 심볼릭 링크 차단, `st_dev` 볼륨 경계 및 Time Machine 스냅샷 제외를 적용한다.
- **터미널 및 MCP 통합**: 단일 바이너리 안에 인터랙티브 TUI(`ratatui` + `crossterm`), 파이프 호환 CLI(`--plain`, `--json`), stdio JSON-RPC 2.0 MCP 서버(`housekeeper mcp`)를 모두 포함한다.
- **macOS 접근 권한**: 보호 영역에 대한 접근은 실행 환경과 권한 설정에 따라 달라진다. 터미널과 MCP 호스트에서 각각 스캔 결과를 확인할 수 있다.

실측 벤치마크 (`housekeeper/target`, 디렉토리 1,301개 / 파일 4,809개, Apple Silicon 내장 NVMe):

| 항목 | `housekeeper --mode strict --plain --min-size 0` | `~/findBigDir.sh` |
| :--- | :--- | :--- |
| 실행 시간 (`real`) | `0.07s` (`69 ms`) | `3.35s` |
| 속도 배수 | 약 `48x` 단축 | 기준 (`1x`) |
| 릴리즈 바이너리 크기 | `1.4 MB` (`lto = "thin"`, `strip = true`, `panic = "abort"`) | 해당 없음 |

## 설치 방법

### 1. Homebrew로 설치 (권장)

현재 저장소(`https://github.com/kklyoon/housekeeper`)가 단일 Homebrew Tap으로 동작한다.

```bash
# Tap 등록 및 설치
brew tap kklyoon/housekeeper https://github.com/kklyoon/housekeeper.git
brew install kklyoon/housekeeper/housekeeper

# 이후 새 버전 배포 시 업데이트
brew update && brew upgrade housekeeper
```

### 2. 소스코드에서 로컬 설치

```bash
cd /Users/<user>/Documents/workspace/housekeeper
cargo install --path .
```

설치 위치는 `~/.cargo/bin/housekeeper`이다. 셸에서 `housekeeper` 명령이 인식되지 않으면 `~/.zshrc`에 아래 경로를 추가한다.

```bash
export PATH="$HOME/.cargo/bin:$PATH"
```

### 3. GitHub Releases 바이너리 설치

GitHub Releases에서 `housekeeper-vX.Y.Z-aarch64-apple-darwin.tar.gz`를 내려받은 뒤 아래 순서로 설치한다.

```bash
tar -xzf housekeeper-vX.Y.Z-aarch64-apple-darwin.tar.gz
cd housekeeper-vX.Y.Z-aarch64-apple-darwin
xattr -dr com.apple.quarantine ./housekeeper
mkdir -p "$HOME/.local/bin"
mv ./housekeeper "$HOME/.local/bin/housekeeper"
```

### 4. MCP 기능을 제외한 최소 빌드 (선택)

```bash
cargo build --release --no-default-features
```

## 빠른 시작 (Quick Start)

```bash
# 1. 홈 디렉토리에서 100 MB 이상 리프 디렉토리를 TUI로 탐색 및 정리
housekeeper ~ --min-size 100M

# 2. 워크스페이스 내 빌드 산출물을 실제 삭제 없이 시뮬레이션
housekeeper ~/Documents/workspace --mode smart --dry-run

# 3. findBigDir.sh 대체용 파이프 출력 (상위 20개)
housekeeper ~ --mode strict --plain --min-size 0 | head -20
```

## 오래 사용하지 않은 앱과 CLI 도구 찾기 및 제거

```bash
housekeeper                              # 기본 90일
housekeeper apps unused --days 180
housekeeper apps uninstall '/Applications/Example.app' --allow-protected
housekeeper apps uninstall '/Applications/Example.app' --allow-protected --apply
housekeeper apps uninstall "$HOME/.local/bin/example" --related "$HOME/.config/example" --allow-protected --apply
```

인자 없는 `housekeeper`와 `apps unused`는 `/Applications`, `~/Applications`, Homebrew cask 앱을 검색한다. CLI는 현재 `PATH`의 비시스템 디렉토리, `~/.local/bin` 같은 일반 설치 경로, Homebrew formula 및 nvm 버전별 실행 경로를 검사한다. 실행 파일, 앱 번들, 번들 ID에 해당하는 사용자 데이터, Homebrew·npm 패키지에 속한 일반 파일 중 가장 최근 접근 시각(`atime`)을 기준으로 기본 90일 이상 지난 항목을 표시한다. 결과의 세 번째 열은 제거에 사용할 경로이고, `기준 파일` 열은 가장 최근에 접근한 파일이다. 검색 자체가 읽는 `Info.plist`와 `package.json`은 기준 파일에서 제외한다. 디렉토리 스캔은 `housekeeper .` 또는 `housekeeper <경로>`로 실행한다.

`apps uninstall`에 목록의 경로를 넘기면 제거 방식과 관련 파일을 미리 보여 준다. `--apply`를 지정하고 `y`를 입력하면 일반 앱과 CLI 실행 파일, 번들 ID로 찾은 앱 데이터 및 반복 지정한 `--related` 경로를 휴지통으로 옮긴다. 보호 경로에는 `--allow-protected`가 필요하다.

Homebrew·npm 패키지를 실제로 제거하려면 `--apply --allow-package-manager`를 사용한다. 패키지 관리자는 선택한 패키지의 설치 범위 전체를 제거하며 Housekeeper가 각 파일을 개별 열거하지는 않는다. cask의 추가 데이터는 `--related`로 직접 지정한다. 기존 `--zap`은 공유 데이터가 제거될 수 있어 차단된다.

설치 기록이 없는 도구의 추가 파일은 `--related`로 지정한다. 소속을 확인할 수 없는 심볼릭 링크는 자동 제거 대상에서 제외한다. `PATH` 밖에 직접 설치한 CLI와 표준 위치 밖의 일반 앱은 경로를 직접 지정할 수 있다. 백업이나 검사도 접근 시각을 갱신할 수 있으며, `noatime` 볼륨에서는 접근 시각이 갱신되지 않는다.

## 인터랙티브 TUI 사용 방법

`stdout`이 터미널(TTY)이고 `--plain`/`--json` 옵션을 지정하지 않으면 자동으로 TUI 화면이 열린다.

```text
+----------------------------------------------------------------------------------+
| housekeeper  path: ~  mode: smart  min: 10.0 MB  [완료] 0.12s | ... (getattrlistbulk)
| filter: [1:ALL 63]  [2:SAFE 42]  [3:WARN 18]  [4:LOCK 3]   search(/):            |
+----------------------------------------------------------------------------------+
| SEL | RISK | SIZE        | BAR      | FILES   | MODIFIED   | PATH                |
| [x] | SAFE |   14.2 GB   | ████████ |  84,210 | 2026-12-18 | ~/.../DerivedData/A |
| [ ] | WARN |    3.4 GB   | ██░░░░░░ |   1,120 | 2026-08-02 | ~/.../android-34    |
| [-] | LOCK |    4.0 KB   | ░░░░░░░░ |       6 | 2026-11-29 | ~/.ssh              |
+----------------------------------------------------------------------------------+
| 선택: 1개 (예상 확보: 14.2 GB)                                                   |
| Space:선택  a:SAFE전체  u:해제  /:검색  m:모드  i:상세  o:Finder  d:휴지통  D:영구삭제  r:재스캔  q:종료
+----------------------------------------------------------------------------------+
```

### 기본 정리 흐름

1. **실행 및 필터링**: `housekeeper ~ --min-size 100M`으로 실행한 뒤 `2` 키를 눌러 `SAFE` 등급 항목만 모아 본다.
2. **내용 확인**: 의심되는 항목에서 `i`(또는 `Enter`)를 눌러 내부 상위 대용량 항목(최대 6개 표시, 8개 조회)을 확인하거나, `o` 키로 Finder에서 직접 연다.
3. **다중 선택**: 삭제할 항목에 커서를 두고 `Space` 키로 선택/해제한다. 필터 결과 내 모든 `SAFE` 항목을 한 번에 고르려면 `a`, 전체 해제는 `u`를 누른다.
4. **삭제 확인 모달**: `d` 키를 누르면 macOS 휴지통 이동 확인 모달이 열린다(복구 가능, 기본값). 복구 불가능한 영구 삭제가 필요할 때만 `D` 키를 누른다. 모달에서 `y` 또는 `Enter`로 실행하고, `n` 또는 `Esc`로 취소한다.
5. **결과 확인**: 하단 상태 바에서 성공/실패 건수와 `statvfs` 기반 볼륨 여유 공간 변화를 확인한 뒤 `q` 또는 `Esc`로 종료한다.

### 키바인딩 레퍼런스

#### 일반 모드

| 키 | 동작 |
| :--- | :--- |
| `↑` / `↓` 또는 `j` / `k` | 목록 커서 1행 이동 |
| `PgUp` / `PgDn` | 목록 커서 15행 이동 |
| `g` / `Home`, `G` / `End` | 최상단 / 최하단 이동 |
| `Space` | 현재 행 삭제 선택 토글 (`LOCK` 항목은 `--allow-protected` 없이는 차단) |
| `a` | 현재 필터 결과 중 `SAFE` 항목 전체 추가 선택 |
| `u` | 모든 선택 해제 |
| `1` / `2` / `3` / `4` | 위험도 필터 전환 (`ALL` / `SAFE` / `WARN` / `LOCK`) |
| `/` | 실시간 경로 검색 모드 진입 |
| `m` | 탐지 모드 순환 전환 (`smart` -> `bundle` -> `strict`) 및 자동 재스캔 |
| `i` 또는 `Enter` | 선택 항목 내부 상위 파일 인스펙터 열기/닫기 |
| `o` | 현재 항목을 Finder에서 보기 (`open -R`) |
| `d` | 선택 항목 삭제 확인 모달 열기 (기본: 휴지통 이동, `--permanent` 지정 시 영구 삭제) |
| `D` | 선택 항목 영구 삭제 확인 모달 열기 (복구 불가 경고 표시) |
| `r` | 현재 경로 재스캔 |
| `?` / `h` | 전체 키맵핑 도움말 팝업 열기/닫기 |
| `q` / `Esc` / `Ctrl+C` | 터미널 상태 복구 후 안전 종료 |

#### 검색 모드 (`/`)

| 키 | 동작 |
| :--- | :--- |
| 문자 입력 | 경로 대소문자 무시 부분 일치 필터 즉시 적용 |
| `Backspace` | 검색어 마지막 글자 삭제 |
| `Enter` | 현재 필터를 유지한 채 일반 모드로 복귀 |
| `Esc` | 검색어 초기화 후 일반 모드로 복귀 |

#### 삭제 확인 모달 (`d` / `D`)

| 키 | 동작 |
| :--- | :--- |
| `y` / `Y` / `Enter` | 모달에 표시된 항목 삭제 실행 (백그라운드 비동기 처리) |
| `n` / `N` / `Esc` | 삭제 취소 및 일반 모드로 복귀 |
| `Ctrl+C` | 즉시 안전 종료 |

## 탐지 모드 및 위험도 분류 기준

### 리프 디렉토리 탐지 모드 (`--mode`)

| 모드 | 동작 방식 | 대표 처리 단위 | 권장 상황 |
| :--- | :--- | :--- | :--- |
| `smart` (기본) | 알려진 캐시/빌드/번들 경계를 가상 리프로 취급하여 하위 전체 용량을 합산 | `node_modules`, `.venv`, `DerivedData/<Project>`, `Archives/<Archive>`, `.gradle/caches/<item>`, `Library/Caches/<item>`, `Cargo.toml` 기반 `target`, `Package.swift` 기반 `.build`, `build.gradle`/`pubspec.yaml`/`CMakeLists.txt` 기반 `build`, `Podfile` 기반 `Pods` | 개발자 머신에서 실용적인 삭제 단위를 한눈에 찾을 때 |
| `bundle` | macOS 패키지/번들 디렉토리를 단일 리프로 취급 | `.app`, `.xcarchive`, `.xcodeproj`, `.xcworkspace`, `.framework`, `.photoslibrary`, `.appex`, `.bundle`, `.kext`, `.plugin`, `.pkg`, `.playground`, `.rtfd` | 앱·아카이브·패키지 단위로 정리할 때 |
| `strict` | 하위 디렉토리가 없는 실제 말단 디렉토리만 집계 | `.../build/intermediates/dex/debug` | 세밀한 말단 폴더를 찾거나 기준 스크립트와 리프 판정을 비교할 때 ([호환 범위](docs/PRD.md#13-findbigdirsh-호환-범위)) |

### 위험도 등급 (`RISK`)

| 등급 | TUI 표기 | 대표 경로 | 기본 동작 |
| :--- | :--- | :--- | :--- |
| **Safe (안전)** | `SAFE` (녹색) | `~/Library/Caches`, `DerivedData`, `~/.gradle/caches`, `~/.npm/_cacache`, `~/.pnpm-store`, `~/.cargo/registry/cache`, `~/.pub-cache`, `~/.cache`, 락파일이 있는 `node_modules`, `__pycache__`, `.next`, `.turbo`, 매니페스트 기반 `target`/`.build`/`build` | `Space` 및 `a` 일괄 선택 허용 |
| **Caution (주의)** | `WARN` (황색) | `~/Library/Developer/Xcode/Archives`(배포 기록/`dSYM` 포함), 락파일 없는 `node_modules`, `~/Library/Android/sdk`, `~/.android/avd`, `CoreSimulator/Devices`, `~/Downloads`, `~/Library/Containers`, 규칙 미분류 경로 | `Space` 개별 선택만 허용 (`a` 일괄 선택 제외) |
| **Protected (보호)** | `LOCK` (적색) | `/System`, `/usr`, `/bin`, `/sbin`, `/Library`, `/Applications`, `~/Library` 등 보호 상위 경로, `~/Documents`, `~/Desktop`, `~/Pictures`, `~/Music`, `~/Movies`, 모든 `.photoslibrary`, `~/.ssh`, `~/.gnupg`, `~/.config`, `~/.aws`, `~/.kube`, `~/Library/Keychains`, `~/Library/Application Support`, `~/Library/Mail`, `~/Library/Messages`, 모든 `.git` | 기본 선택 잠금(`[-]`). `--allow-protected` 필요 |

- `~/Documents/workspace` 하위에 프로젝트가 있더라도 일반 문서, `.git`/`.ssh`, `.photoslibrary`는 `LOCK`으로 유지되며, 락파일이 확인된 `node_modules`나 `Cargo.toml` 기반 `target`(하위 디렉토리 포함)은 `SAFE`로 분류된다. 단, `~/Library/Keychains`, `~/Library/Application Support` 등 민감 보호 경로는 항상 프로젝트 산출물 규칙보다 우선한다.
- `/`, `/Users`, `/System`, `/usr`, `/bin`, `/sbin`, `/etc`, `/var`, `/private`, `/dev`, `/Library`, `/Applications`, `$HOME` 및 현재 스캔 루트 자체는 어떤 옵션으로도 삭제할 수 없다.
- 폴더 삭제 전 보호된 하위 경로를 검사한다. TUI와 MCP는 확인한 `(st_dev, st_ino)`를 실행 직전에 재검증한다. 휴지통 이동 실패 시 원본을 유지한다.

## CLI 옵션 레퍼런스 및 레시피

### 전체 옵션

| 옵션 / 인자 | 기본값 | 설명 |
| :--- | :--- | :--- |
| `[PATH]` | `.` | 스캔 시작 루트 경로 |
| `--mode <strict\|bundle\|smart>` | `smart` | 리프 디렉토리 탐지 모드 |
| `--min-size <SIZE>` | `10M` | 최소 할당 용량 필터 (`0`, `500K`, `100M`, `1.5G`, `2GiB` 등 SI/Binary 지원) |
| `--top <N>` | `200` | 메모리에 유지하고 표시할 최대 결과 개수 |
| `--exclude <PATTERN>` | 없음 | 추가 스캔 제외 경로/이름 패턴 (여러 번 지정 가능) |
| `--threads <N>` | 자동 (4~8) | 병렬 워커 스레드 수 (최대 16으로 클램프) |
| `--plain` | 꺼짐 | `용량\t경로` 형식의 탭 구분 출력 (`stdout`이 파이프일 때 자동 활성화) |
| `--json` | 꺼짐 | 스캔 통계 및 `entries` 배열을 포함한 JSON 출력 |
| `--permanent` | 꺼짐 | TUI `d` 키의 기본 삭제 방식을 휴지통 이동 대신 영구 삭제로 변경 (확인 모달 유지) |
| `--allow-protected` | 꺼짐 | `LOCK` 보호 경로의 선택 잠금 해제 (절대 금지 경로는 계속 차단) |
| `--dry-run` | 꺼짐 | 삭제 확인 시 실제 삭제하지 않고 예정 내역만 보고 |
| `--binary-units` | 꺼짐 | 용량을 Binary 단위(1024 기준, `KiB`/`MiB`/`GiB`)로 표시 |
| `mcp` (서브커맨드) | 읽기 전용 | stdio JSON-RPC 2.0 MCP 서버 기동 (`--allow-delete`로 삭제 도구 활성화) |
| `-h`, `--help` | 해당 없음 | 도움말 출력 |
| `-V`, `--version` | 해당 없음 | 버전 출력 |

### 자주 쓰는 셸 레시피

```bash
# 특정 폴더를 제외하고 500 MB 이상 항목을 탭 구분으로 확인
housekeeper ~ --exclude "~/Library/Developer/CoreSimulator" --min-size 500M --plain

# JSON 출력에서 SAFE 등급 경로와 용량만 jq로 추출
housekeeper ~/Documents/workspace --json --min-size 50M \
  | jq -r '.entries[] | select(.risk_level == "safe") | "\(.allocated_bytes)\t\(.path)"'

# Binary(GiB) 단위로 상위 50개 확인
housekeeper ~ --binary-units --top 50

# 삭제 없이 동작 미리 점검 (TUI에서 d 또는 D 확인 시 실제 파일 유지)
housekeeper ~/Library/Caches --dry-run
```

## MCP 서버 사용 방법 (AI 에이전트 연동)

`housekeeper mcp`는 개행 구분 JSON-RPC 2.0(stdio Transport) 기반 MCP 서버를 내장한다. `stdout`은 JSON-RPC 프레임 전용이며, 모든 진단 로그는 `stderr`로만 분리 출력된다.

### 클라이언트 설정 예시 (`mcp_config.json`)

```json
{
  "mcpServers": {
    "housekeeper": {
      "command": "/Users/<user>/.cargo/bin/housekeeper",
      "args": ["mcp"]
    }
  }
}
```

기본 설정은 읽기 전용이다. 실제 사용자의 확인을 요구하도록 구성한 호스트에서 휴지통 이동이 필요하면 `args`를 `["mcp", "--allow-delete"]`로 변경한다. 영구 삭제 또는 `LOCK` 보호 해제는 각각 `--allow-permanent` 또는 `--allow-protected`를 추가해야 한다. 보호 경로는 계획에도 `allow_protected: true`를 명시해야 한다. 삭제 계획은 요청당 경로 64개, 세션당 동시 활성 계획 32개로 제한된다.

### 제공 도구 (Tools) 및 리소스 (Resources)

| 이름 | 종류 / 성질 | 주요 파라미터 | 설명 |
| :--- | :--- | :--- | :--- |
| `scan_leaf_dirs` | Tool (읽기 전용) | `path` (필수), `mode`, `min_size`, `top_n` (1~500, 기본 50), `risk_filter`, `exclude` | 스캔 통계와 위험도가 분류된 리프 디렉토리 목록 반환 |
| `inspect_dir` | Tool (읽기 전용) | `path` (필수), `top_files` (1~50, 기본 10) | 정규화 경로, 위험도, 규칙 사유, 내부 상위 대용량 항목 반환 |
| `plan_delete` | Tool (`--allow-delete` 필요) | `paths` (필수), `method` (`"trash"`\|`"permanent"`), `allow_protected` | `realpath` 검증, 승인/거부 목록 분류, 예상 확보 용량 계산, 1회용 `plan_id`(TTL 300초) 발급 |
| `execute_delete` | Tool (`--allow-delete` 필요) | `plan_id` (필수), `confirm` (`true` 필수) | `plan_id`를 1회 소진하여 삭제 실행, 항목별 결과 및 `statvfs` 여유 공간 변화 반환 |
| `housekeeper://rules` | Resource (읽기 전용) | 없음 | 현재 활성화된 위험도 및 Smart Unit 경계 규칙(JSON) 조회 |

### 2단계 안전 삭제 흐름

1. 에이전트가 `plan_delete`를 호출하여 삭제 후보, 거부 사유, 예상 확보 용량, 1회용 `plan_id`를 받는다.
2. 사용자가 호스트 에이전트 화면에서 대상 목록과 방식을 확인한다.
3. 확인 후 에이전트가 `execute_delete(plan_id, confirm: true)`를 호출한다.
4. 사용한 `plan_id`는 즉시 폐기되므로 동일 ID 재호출(Replay)은 거부되며, TTL 300초 경과 시에도 만료 처리된다.

### MCP 서버 동작 빠른 점검 (stdio)

```bash
printf '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}\n{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}\n' \
  | housekeeper mcp
```

## 사용자 설정 파일 (`~/.config/housekeeper/config.toml`)

설정 파일은 선택 사항이며, 우선순위는 **CLI 옵션 > `config.toml` > 내장 기본값** 순서다. (`excludes`와 `custom_*` 패턴은 누적/병합된다.)

```toml
default_mode = "smart"
default_min_size = "100M"
default_top = 200
binary_units = false

# 스캔에서 항상 제외할 절대 경로 또는 이름 패턴
excludes = [
  "~/Documents/important_archive",
  "old_backups"
]

# 사용자 정의 안전 규칙 (~/Documents 등 상위 보호 영역 외 경로에 적용)
custom_safe_rules = [
  "~/tmp_builds/*"
]

# 사용자 정의 보호 규칙 (기본 Safe 규칙보다 우선)
custom_protected_rules = [
  "~/Documents/workspace/prod_data"
]
```

## macOS 권한 설정 및 문제 해결

- **헤더에 `skip: N`이 크게 표시되는 경우**: 접근 권한 부족 등으로 일부 디렉토리가 스캔에서 빠졌을 수 있다. 보호 경로를 스캔해야 한다면 시스템 설정의 개인정보 보호 및 보안에서 전체 디스크 접근 권한을 확인한 뒤, 실제 사용하는 터미널 또는 MCP 호스트에서 해당 경로를 다시 스캔한다.
- **삭제 후 Finder 여유 공간이 바로 늘어나지 않는 경우**: APFS 로컬 스냅샷(Time Machine)이나 Purgeable 공간이 블록을 점유하고 있을 수 있다. `tmutil listlocalsnapshots /` 명령으로 스냅샷 존재 여부를 확인할 수 있다.
- **`housekeeper: command not found`**: `cargo install --path .`로 설치했다면 `~/.cargo/bin`이 `PATH`에 포함되어 있는지 확인하고 `source ~/.zshrc`를 실행한다.
- **GitHub Releases 다운로드 바이너리 실행 차단(Gatekeeper)**: `xattr -dr com.apple.quarantine <housekeeper 경로>`를 1회 실행하여 격리 속성을 해제한다.

## 개발 및 GitHub 릴리즈 배포

### 로컬 검증 명령

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo check --no-default-features
cargo build --release
```

### 릴리즈 태그 배포

`v*` 태그를 푸시하면 `.github/workflows/release.yml`이 `macos-latest` 러너에서 테스트 실행, `aarch64-apple-darwin` 릴리즈 빌드, `.tar.gz` 패키징 및 SHA-256 체크섬 생성 후 GitHub Releases에 업로드한다.

```bash
git tag v0.1.0
git push origin v0.1.0
```
