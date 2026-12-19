# Housekeeper 제품 기획서 (Product Requirements Document)

* 문서 버전: 2.2 (PRD 검토 보안/정합성 보완본)
* 작성일: 2026-12-19
* 언어 및 툴체인: Rust (Edition 2024, `rustc 1.92.0+`)
* 대상 플랫폼: macOS 14 (Sonoma) 이상, Apple Silicon (`aarch64-apple-darwin`) 전용
* 인터페이스: CLI + 인터랙티브 TUI (`ratatui` + `crossterm`) + MCP 서버 (stdio JSON-RPC 2.0)
* 배포 형태: 개인용 (GitHub 소스 관리 + 로컬 `cargo install` / GitHub Releases)
* 기준 스크립트: `/Users/kkl/findBigDir.sh`

***

## 1. 프로젝트 개요 (Overview)

**Housekeeper**(가칭)는 macOS 디스크 내 대용량 리프 디렉토리(Leaf Directory)를 초고속으로 탐색하여 터미널 목록에 표시하고, `Space` 바로 삭제 대상을 다중 선택한 뒤 안전하게 정리할 수 있는 초경량 Rust CLI/TUI 유틸리티다.

### 1.1 기존 스크립트 분석 (`findBigDir.sh`)

```bash
find . -type d -print0 \
  | while IFS= read -r -d '' d; do
      find "$d" -mindepth 1 -type d -print -quit | grep -q . || du -sh "$d"
    done \
  | sort -hr | head -100
```

위 스크립트는 하위 디렉토리가 없는 리프 디렉토리를 찾아 용량순 상위 100개를 출력한다. 그러나 홈 디렉토리(`~`) 등 대규모 트리에서는 아래 4가지 구조적 병목이 발생한다.

1. **디렉토리당** **`fork`/`exec`** **오버헤드**: 디렉토리마다 서브셸에서 `find`, `grep`, `du` 프로세스를 반복 생성하여 수만 개 디렉토리 탐색 시 수십만 건의 프로세스 스폰 비용이 발생한다.
2. **3중 중복 파일시스템 탐색(Redundant Traversal)**: 전체 디렉토리 열거(`find`), 자식 디렉토리 존재 확인(`find -mindepth 1`), 크기 계산(`du -sh`)을 각각 별도로 수행하여 디스크 메타데이터(Metadata) 조회가 3회 이상 반복된다.
3. **단일 스레드 I/O(Single-Threaded I/O)**: 직렬 `while` 루프로 실행되어 Apple Silicon NVMe SSD의 병렬 I/O 대역폭을 활용하지 못한다.
4. **APFS 및 안전성 인식 부재**: macOS 번들(`.app`, `.xcarchive`), iCloud Dataless 파일, 하드 링크(Hard Link) 중복, 보호 디렉토리(`~/.ssh`, `~/Documents` 등), 심볼릭 링크(Symlink) 루프 및 Firmlink 중복 계상 문제를 구분하지 못한다.

### 1.2 핵심 가치 및 설계 방향

* 기존 스크립트 대비 **수십\~수백 배 빠른 단일 패스 병렬 탐색(Single-Pass Parallel Traversal)** 구현
* 기동 10 ms 미만, 단일 바이너리 3.5 MB 미만의 **초경량 Rust CLI/TUI** 제공
* 터미널 안에서 탐색 결과를 즉시 확인하고 `Space` 선택 -> 확인 모달 -> 휴지통 이동/영구 삭제까지 단일 워크플로로 완결
* 파이프(`|`) 또는 `--plain` 옵션 시 `findBigDir.sh`를 그대로 대체하는 스크립트 친화 출력 지원
* 단일 바이너리 내 `housekeeper mcp` 서브커맨드를 내장하여 AI 에이전트(Antigravity, Claude Code, Cursor 등)가 동일한 초고속 스캔 엔진과 안전 삭제 정책을 재사용 가능하도록 설계

***

## 2. 성능 목표 및 비기능 요구사항 (Performance Targets & NFRs)

| 항목                   | 목표 수치         | 비고 및 측정 기준                                                                  |
| :------------------- | :------------ | :-------------------------------------------------------------------------- |
| 릴리즈 바이너리 크기          | 3.5 MB 미만     | `serde_json` 및 MCP 서버 포함, `lto = "thin"`, `strip = true`, `panic = "abort"` |
| 콜드 스타트(Cold Start)   | 10 ms 미만      | 바이너리 호출 후 TUI 프레임 렌더링 시작까지 (MCP 서버 `initialize` 응답 10 ms 미만 포함)             |
| TUI 유휴 메모리(Idle RAM) | 10 MB 미만      | 스캔 완료 후 대기 상태 RSS 기준                                                        |
| 피크 스캔 메모리(Peak RAM)  | 50 MB 미만      | 파일 100만 개 스캔 시 RSS 기준                                                       |
| 스캔 속도                | 1\~2초 이내      | Apple Silicon NVMe 기준 파일 50만 개 / 디렉토리 5만 개                                  |
| 최초 증분 결과 표시          | 100 ms 미만     | 스캔 진행 중 상위 후보가 TUI 테이블에 즉시 반영                                               |
| 화면 갱신 및 안정성          | 15 Hz 쓰로틀링    | 키 입력은 즉시 반영, 패닉/`Ctrl+C` 시 터미널 상태 100% 복구                                   |
| MCP 입출력 순수성          | `stdout` 전용   | `stdout`은 JSON-RPC 2.0 프레임 전용, 모든 진단 및 에러 로그는 `stderr`로만 분리 출력              |

> 가정 및 측정 조건: 성능 목표는 Apple Silicon 내장 APFS SSD 기준이며 iCloud 다운로드를 방지하기 위해 `SF_DATALESS` 제외를 전제로 한다. 벤치마크는 장비 사양, 파일 트리(디렉토리/파일 수), 페이지 캐시 상태(Cold/Warm), 반복 횟수(중앙값)를 명시하며 TUI 기동 시간, MCP `initialize` 응답 시간, 스캔 시간을 각각 분리 측정한다.

### 1.3 `findBigDir.sh` 호환 범위

| 비교 항목 | `findBigDir.sh` (`du -sh`) | `housekeeper --mode strict --plain` |
| :--- | :--- | :--- |
| 리프 판별 기준 | 하위 디렉토리 0개인 말단 디렉토리 | 동일 (제외/타 볼륨 하위 디렉토리도 존재하면 비리프 판정) |
| 용량 기준 및 단위 | Binary(1024), 디렉토리 자체 블록 포함 | SI(1000, `--binary-units` 선택), 일반 파일 할당 블록 합계 |
| 하드 링크 중복 제거 | 없음 (`du` 호출별 중복 계상) | 전역 `(st_dev, st_ino)` 중복 제거 |
| 기본 출력 개수 | 상위 100개 (`head -100`) | 기본 `--top 200` (`--top 100`으로 동일 설정 가능) |

***

## 3. 기술 스택 및 크레이트 선정 (Tech Stack & Crate Selection)

### 3.1 GUI 대신 Rust CLI/TUI를 선정한 이유

* **기동 속도 및 메모리**: AppKit/SwiftUI 윈도우 초기화 비용이 없으므로 바이너리 크기 3.5 MB 미만, 콜드 스타트 10 ms 미만을 달성한다.
* **TCC 권한 상속**: CLI 바이너리는 자신을 실행한 터미널(Terminal.app, iTerm2, Ghostty, Warp 등)의 `Full Disk Access(TCC)` 권한을 그대로 상속받는다. 따라서 `.app` 번들 재빌드마다 `CDHash`가 바뀌어 권한이 초기화되는 문제가 발생하지 않으며, 유료 Developer ID 인증서나 자체 서명 인증서 관리도 불필요하다.
* **스크립트 호환성**: TTY가 아닐 때(파이프 연결 시) 자동으로 텍스트 출력으로 전환되어 `findBigDir.sh`의 직접 대체재(Drop-in Replacement)로 동작한다.

### 3.2 최소 의존성 크레이트(Crate) 선정

| 크레이트                                    | 용도                | 선정 근거                                                                |
| :-------------------------------------- | :---------------- | :------------------------------------------------------------------- |
| `clap` (`derive`)                       | CLI 인자 파싱         | 옵션 검증, 도움말 자동 생성, `--plain`/`--json` 모드 제어                           |
| `ratatui` + `crossterm`                 | 인터랙티브 TUI 및 입력 처리 | 대체 화면(Alternate Screen) 기반 플리커 없는 렌더링 및 키보드 이벤트 처리                   |
| `libc`                                  | macOS 시스템 콜 FFI   | `getattrlistbulk(2)`, `open`, `fstatfs`, `realpath`, `statvfs` 직접 호출 |
| `crossbeam-deque` + `crossbeam-channel` | 병렬 워커 풀 및 진행률 채널  | 작업 훔치기 큐(Work-Stealing Queue)로 깊은 서브트리 편중 완화 및 스레드 간 경량 통신           |
| `rustc-hash`                            | 고속 해시 집합          | 하드 링크 중복 제거용 `(dev, ino)` 집합 조회 오버헤드 최소화                             |
| `trash`                                 | 휴지통 이동            | macOS 네이티브 `NSFileManager` API를 직접 호출하여 AppleScript 팝업 없이 안전 삭제      |
| `serde` + `serde_json`                  | JSON 직렬화 및 역직렬화  | `--json` 출력과 MCP stdio JSON-RPC 2.0 프레임 처리 공용                         |

> 참고: 사용자 정의 설정 파일 파싱이 필요한 Phase 3에서만 `toml`을 추가하여 초기 컴파일 시간과 바이너리 크기를 최소화한다.

***

## 4. 핵심 스캔 엔진 설계 (Ultra-Fast Leaf Scanner Engine)

### 4.1 단일 패스 병렬 탐색 (Single-Pass Parallel Traversal)

각 디렉토리 엔트리를 단 한 번만 읽어 두 가지 정보를 동시에 계산한다.

* `has_subdir`: 현재 탐지 모드 규칙을 반영한 하위 디렉토리 존재 여부
* `direct_allocated_bytes` / `direct_logical_bytes` / `direct_file_count`: 해당 디렉토리 바로 아래 일반 파일들의 합계 용량 및 개수

탐색 완료 시 `has_subdir == false`인 디렉토리만 리프 후보로 판정하므로, 기존 `findBigDir.sh`의 자식 존재 확인용 2차 `find`와 크기 계산용 `du` 호출을 완전히 제거한다.

### 4.2 macOS `getattrlistbulk(2)` FFI 및 POSIX 폴백

* **기본 경로 (`src/scanner/bulk_macos.rs`)**: `readdir` + `lstat` 조합(파일당 시스템 콜 1회) 대신 macOS 커널 일괄 조회 시스템 콜 `getattrlistbulk(2)`를 호출한다.
* 요청 속성(Attribute) 목록:
  * `ATTR_CMN_NAME`: 엔트리 이름 (인라인 버퍼 오프셋 참조)
  * `ATTR_CMN_OBJTYPE`: 파일 유형 (`VREG`, `VDIR`, `VLNK` 등)
  * `ATTR_CMN_FILEID`: 파일 식별자(`inode`) — 하드 링크 중복 제거 및 루프 방지용
  * `ATTR_CMN_MODTIME`: 최종 수정 시각
  * `ATTR_CMN_FLAGS`: `SF_DATALESS` (`0x40000000`) 등 파일 플래그 — `open()` 없이 iCloud 상태 판별
  * `ATTR_FILE_ALLOCSIZE`: 실제 디스크 할당 크기 (기본 용량 기준)
  * `ATTR_FILE_TOTALSIZE`: 논리적 파일 크기 (상세 보기 보조 기준)
  * `ATTR_FILE_LINKCOUNT`: 하드 링크 참조 수
* 버퍼 전략: 워커 스레드마다 \*\*64 KB 재사용 버퍼(`Vec<u8>`)\*\*를 1회만 할당하여 매 디렉토리 스캔 시 힙 재할당을 배제한다.
* **폴백 경로 (`src/scanner/fallback.rs`)**: exFAT 외장 디스크나 SMB/NFS 네트워크 볼륨 등 `getattrlistbulk(2)`가 `ENOTSUP`를 반환하는 파일시스템에서는 자동으로 `read_dir` + `lstat` 기반 폴백 스캐너로 전환한다.

### 4.3 병렬 워커 풀 (Bounded Worker Pool)

* 워커 수: **4\~8개 제한** (기본값은 논리 코어 수 기준 동적 산정하되 상한 8개, `--threads`로 재정의 가능). APFS는 과도한 동시 디렉토리 오픈 시 `vnode` 락 경합(Lock Contention)으로 처리량이 저하된다.
* 작업 분배: `crossbeam-deque`의 작업 훔치기 큐(Work-Stealing Queue)를 사용하여 깊은 서브트리 편중 시 유휴 워커가 대기 디렉토리를 가져간다.
* 진행률 전송: `crossbeam-channel`을 통해 15 Hz(약 66 ms 주기)로만 TUI 스레드에 스냅샷을 전송한다.

### 4.4 저메모리 핫 루프 (Low-Memory Hot Loop)

* 디렉토리 열거 내부 루프에서는 raw 바이트 슬라이스(`&[u8]`) 위에서 오프셋 경계 검사와 수치 누적만 수행한다.
* `PathBuf` 및 `LeafEntry` 힙 할당은 **최소 용량 필터(`--min-size`)를 통과하거나 Top-N 최소 힙(`BinaryHeap<Reverse<...>>`)에 진입하는 리프 디렉토리**에 한해서만 수행한다.
* 전체 파일 트리를 메모리에 보관하지 않으므로 파일 100만 개 스캔 시에도 피크 메모리를 50 MB 미만으로 유지한다.

### 4.5 APFS 및 macOS 정확성 규칙

1. **할당 크기 기준**: APFS 희소 파일(Sparse File) 및 블록 정렬을 반영하기 위해 `ATTR_FILE_ALLOCSIZE`를 기본 용량 기준으로 사용한다.
2. **iCloud Dataless 파일 처리**: `ATTR_CMN_FLAGS`에 `SF_DATALESS`가 설정된 항목은 `open()`이나 내용 읽기를 수행하지 않아 원격 다운로드를 차단하고, 로컬 디스크 점유량 합계에서 제외하되 건수만 별도 기록한다.
3. **하드 링크 중복 제거(Hard-Link Deduplication)**: `link_count > 1`인 일반 파일에 한해 샤딩된(Sharded) `(dev, ino)` `FxHashSet`으로 기집계 여부를 확인한다. 대다수의 `link_count == 1` 파일은 해시 조회를 건너뛰어 성능을 유지한다.
4. **심볼릭 링크 차단**: 디렉토리 오픈 시 `O_NOFOLLOW | O_RDONLY | O_DIRECTORY` 플래그를 사용하여 심볼릭 링크 루프 및 이중 집계를 방지한다.
5. **볼륨 경계 및 가상 파일시스템 제외**: 루트 스캔 경로의 `st_dev`와 다른 마운트 포인트 진입을 기본 차단하고, `/dev`, `/System/Volumes/Data` Firmlink 루프, Time Machine 로컬 스냅샷(`com.apple.TimeMachine.*`) 경로를 탐색에서 제외한다.

***

## 5. 리프 디렉토리 탐지 모드 (Leaf Detection Modes)

엄격한 리프 디렉토리(`findBigDir.sh` 기준)는 내부 구조가 깊은 개발 산출물에서 정작 삭제하려는 상위 단위가 아닌 잘게 쪼개진 말단 폴더만 노출하는 한계가 있다. 예를 들어 `node_modules` 내부의 `dist` 수백 개나 `.xcarchive` 내부의 `dSYMs`가 개별 항목으로 나열된다.

이를 해결하기 위해 3가지 탐지 모드를 제공하며, TUI 실행 중 `m` 키로 즉시 전환(재스캔)할 수 있다.

| 모드 (`--mode`) | 동작 정의                                                    | 대표 처리 예시                                                                              | 적합한 사용 상황                        |
| :------------ | :------------------------------------------------------- | :------------------------------------------------------------------------------------ | :------------------------------- |
| `strict`      | 하위 디렉토리가 0개인 실제 말단 디렉토리만 집계 (`findBigDir.sh` 100% 호환)    | `.../build/intermediates/dex/debug`                                                   | 스크립트와 동일한 결과를 검증하거나 세밀한 폴더를 찾을 때 |
| `bundle`      | macOS 패키지/번들 디렉토리를 단일 원자적 리프(Atomic Leaf)로 취급            | `.app`, `.xcarchive`, `.xcodeproj`, `.framework`, `.photoslibrary`                    | 앱, 아카이브, 패키지 단위로 용량을 정리할 때       |
| `smart` (기본값) | 알려진 캐시/빌드 산출물 경계를 가상 리프(Virtual Leaf)로 취급하여 하위 전체 용량을 합산 | `node_modules`, `DerivedData/<Project>`, `.gradle/caches`, `target`, `build`, `.venv` | 개발자 머신에서 실용적인 삭제 단위를 즉시 찾을 때     |

> 참고: `bundle` 및 `smart` 모드에서 가상 리프로 지정된 디렉토리의 내부 서브트리는 추가 리프 후보를 생성하지 않고 집계 누적(Accumulation) 전용 모드로 단일 패스 스캔한다. 중첩된 가상 리프가 있으면 바깥쪽 가상 리프가 우선한다. 병렬 탐색 시 여러 리프에 걸친 하드 링크는 먼저 방문한 리프에만 용량이 귀속되므로 스캔마다 표시값이 달라질 수 있으며, 한쪽 리프만 삭제하면 실제 디스크 공간은 즉시 회수되지 않을 수 있다.

***

## 6. CLI 명령어 인터페이스 및 출력 모드 (CLI Interface & Pipe Mode)

### 6.1 명령어 사용 예시

```bash
# 현재 디렉토리를 Smart Unit 모드로 스캔하고 인터랙티브 TUI 실행
housekeeper

# 홈 디렉토리 대상, 최소 100MB 이상, 상위 200개 TUI 실행
housekeeper ~ --mode smart --min-size 100M --top 200

# findBigDir.sh 호환 파이프/텍스트 출력 모드 (stdout이 TTY가 아닐 때 자동 전환)
housekeeper ~ --mode strict --plain | head -20

# JSON 출력 (후처리 스크립트 연계)
housekeeper ~/workspace --json --min-size 500M

# 삭제 시뮬레이션 (실제 삭제 없이 대상 검증)
housekeeper ~/Library/Caches --dry-run

# stdio 기반 MCP 서버 실행 (기본 휴지통 이동 및 보호 경로 잠금 유지)
housekeeper mcp

# MCP 서버에서 영구 삭제 또는 보호 경로 접근을 명시적으로 허용할 때 (주의 필요)
housekeeper mcp --allow-permanent --allow-protected
```

### 6.2 주요 옵션

| 옵션                               | 기본값       | 설명                                                                     |
| :------------------------------- | :-------- | :----------------------------------------------------------------------- |
| `mcp` (서브커맨드)                     | 없음        | stdio JSON-RPC 2.0 기반 MCP 서버 기동 (`--allow-permanent`, `--allow-protected` 조합 가능) |
| `[PATH]`                         | `.`       | 스캔 시작 루트 경로                                                              |
| `--mode <strict\|bundle\|smart>` | `smart`   | 리프 디렉토리 탐지 모드                                 |
| `--min-size <SIZE>`              | `10M`     | 결과에 포함할 최소 할당 크기 (예: `500K`, `100M`, `1G`)    |
| `--top <N>`                      | `200`     | 메모리에 유지하고 표시할 최대 결과 개수                        |
| `--exclude <GLOB>`               | 없음        | 추가 스캔 제외 경로 패턴 (반복 지정 가능)                     |
| `--threads <N>`                  | 자동 (최대 8) | 병렬 워커 스레드 수                                   |
| `--plain`                        | 꺼짐        | `용량\t경로` 형식의 탭 구분 텍스트 출력 (`findBigDir.sh` 대체) |
| `--json`                         | 꺼짐        | JSON 배열 형식 출력                                 |
| `--permanent`                    | 꺼짐        | 기본 삭제 동작을 휴지통 이동 대신 영구 삭제로 변경 (확인 모달 유지)      |
| `--allow-protected`              | 꺼짐        | `Protected` 등급 경로의 선택 잠금 해제 (주의 필요)           |
| `--dry-run`                      | 꺼짐        | 삭제 확인 시 실제 삭제를 수행하지 않고 수행 예정 로그만 출력           |

### 6.3 TTY 자동 감지

* `stdout`이 TTY인 경우(기본): 인터랙티브 TUI 화면으로 진입한다.
* `stdout`이 파이프/리다이렉션인 경우(또는 `--plain` / `--json` 명시 시): TUI를 띄우지 않고 스캔 완료 후 결과만 출력하고 종료한다.

***

## 7. 인터랙티브 TUI 및 키바인딩 설계 (Interactive TUI & Keybindings)

### 7.1 TUI 화면 와이어프레임

```text
+----------------------------------------------------------------------------------+
| housekeeper  path: ~   mode: smart   min: 10M   1.2s | 412k files | skip: 12     |
| filter: [all 63]  [SAFE 42]  [WARN 18]  [LOCK 3]   search: /                     |
+----------------------------------------------------------------------------------+
| SEL | RISK | SIZE        | BAR      | FILES   | MODIFIED   | PATH                |
|-----|------|-------------|----------|---------|------------|---------------------|
| [x] | SAFE |   14.2 GB   | ████████ |  84,210 | 2026-12-18 | ~/.../DerivedData/A |
| [x] | SAFE |    6.8 GB   | ████░░░░ |  31,004 | 2026-12-10 | ~/.gradle/caches/m2 |
| [ ] | WARN |    3.4 GB   | ██░░░░░░ |   1,120 | 2026-08-02 | ~/.../android-34    |
| [-] | LOCK |    4.0 KB   | ░░░░░░░░ |       6 | 2026-11-29 | ~/.ssh              |
+----------------------------------------------------------------------------------+
| Inspector (top files) — ~/Library/Developer/Xcode/DerivedData/MyApp-a8f3...      |
|  1. Build/Products/Debug-iphonesimulator/MyApp.app                       4.1 GB  |
|  2. Index.noindex/DataStore                                              3.8 GB  |
|  3. ModuleCache.noindex                                                  1.9 GB  |
+----------------------------------------------------------------------------------+
| Selected: 2 (21.0 GB) | Space:select  a:safe  u:clear  d:trash  D:rm  i:info q:exit
+----------------------------------------------------------------------------------+
```

삭제 확인 모달(`d` 또는 `D` 입력 시 오버레이):

```text
+----------------------- 삭제 확인 (휴지통 이동) -----------------------+
| 선택 항목: 2개    확보 예상 용량: 21.0 GB                            |
| 방식: macOS 휴지통으로 이동 (복구 가능)                              |
|                                                                      |
|  - ~/Library/Developer/Xcode/DerivedData/MyApp-a8f3...   (14.2 GB)   |
|  - ~/.gradle/caches/modules-2                            ( 6.8 GB)   |
|                                                                      |
| 실행하시겠습니까?  [y / Enter] 확인      [n / Esc] 취소              |
+----------------------------------------------------------------------+
```

### 7.2 키바인딩 목록

| 키                           | 동작                                                  |
| :-------------------------- | :-------------------------------------------------- |
| `↑` / `↓` 또는 `j` / `k`      | 목록 커서 이동                                            |
| `PgUp` / `PgDn` / `g` / `G` | 페이지 단위 이동 / 최상단·최하단 이동                              |
| `Space`                     | 현재 행 삭제 선택 토글 (`LOCK` 보호 항목은 기본 차단)                 |
| `a`                         | 현재 필터 결과 중 `SAFE` 등급 항목 전체 선택                       |
| `u`                         | 모든 선택 해제                                            |
| `/`                         | 실시간 경로 필터 입력 모드 진입 (`Esc`로 해제)                      |
| `m`                         | 탐지 모드 순환 전환 (`smart` -> `bundle` -> `strict`), 기존 선택 초기화 및 재스캔 |
| `i` 또는 `Enter`              | 선택 항목 내부 상위 5\~10개 파일 인스펙터 토글(지연 로딩)                |
| `o`                         | 현재 항목을 Finder에서 열기 (`open -R <path>`)               |
| `d`                         | 선택 항목 휴지통 이동 확인 모달 표시 (기본 안전 삭제)                    |
| `D`                         | 선택 항목 영구 삭제 확인 모달 표시 (강조 경고)                        |
| `r`                         | 현재 경로 재스캔 (기존 선택 유지)                                |
| `?` / `h`                   | 전체 키맵핑 도움말 팝업 열기/닫기                                |
| `q` / `Ctrl+C`              | 터미널 상태 복구 후 안전 종료                                   |
| `Esc`                       | 상태별 동작: 일반 종료 / 검색 초기화 및 복귀 / 도움말 닫기 / 삭제 모달 취소     |

***

## 8. 위험도 분류 및 안전 삭제 정책 (Risk Classification & Safe Deletion)

### 8.1 3단계 규칙 엔진 (Rule Engine) 및 우선순위

매칭 우선순위는 다음 순서를 엄격히 따른다 (`/Library`와 `~/Library`는 별도 구분).

1. 절대 금지 경로(`/`, `$HOME`, `/System`, `/usr`, `/bin`, `/sbin`, `/etc`, `/var`, `/private`, `/dev`, `/Library`, `/Applications`) 및 그 상위 디렉토리(`/Users` 등)
2. 시스템 루트 하위 경로(`/System/*`, `/Library/*`, `/Applications/*` 등)
3. 사용자 정의 Protected 규칙 (`custom_protected_rules`)
4. 위치 무관 보호 이름(`.git`, `.ssh`, `.gnupg`) 및 전역 `.photoslibrary`
5. 민감 홈 보호 경로(`.ssh`, `.gnupg`, `.config`, `.aws`, `.kube`, `~/Library/Keychains`, `~/Library/Application Support`, `~/Library/Mail`, `~/Library/Messages`)
6. 모든 보호 경로(기본 + 사용자 정의)의 엄격한 상위 디렉토리(`~/Library` 등)
7. 재생성 가능성이 확인된 프로젝트 산출물(`Cargo.toml` 기반 `target`, `Package.swift` 기반 `.build`, `build.gradle`/`pubspec.yaml`/`CMakeLists.txt` 기반 `build`, 락파일이 있는 `node_modules`, `__pycache__`, `.next`, `.turbo` 등)
8. 일반 사용자 데이터 보호 경로(`~/Documents`, `~/Desktop`, `~/Pictures`, `~/Music`, `~/Movies`)
9. 사용자 정의 Safe 규칙 (`custom_safe_rules`) -> 기본 Safe -> 기본 Caution -> 미분류(Caution)

| 등급                 | TUI 표기      | 대표 경로 패턴                                                                                                                                                                                                                                                                                                                                                  | 기본 정책                                             |
| :----------------- | :---------- | :-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | :------------------------------------------------ |
| **Safe (안전)**      | `SAFE` (녹색) | `~/Library/Caches/*`<br>`~/Library/Developer/Xcode/DerivedData/*`<br>`~/.gradle/caches/*`<br>`~/.npm/_cacache`<br>`~/.cache/*`<br>락파일이 있는 `node_modules`<br>매니페스트 기반 `target`/`.build`/`build` | `Space` 및 `a` 일괄 선택 허용                            |
| **Caution (주의)**   | `WARN` (황색) | `~/Library/Developer/Xcode/Archives/*` (배포 기록/dSYM 포함)<br>락파일 없는 `node_modules`<br>`~/Library/Android/sdk/*`<br>`~/.android/avd/*`<br>`~/Downloads/*`<br>규칙 미분류(Unclassified) 경로 | 개별 `Space` 수동 선택만 허용 (`a` 일괄 선택 제외)               |
| **Protected (보호)** | `LOCK` (적색) | `/System`, `/Library`, `/Applications`<br>`~/Library` 등 보호 상위 경로<br>`~/Documents`, `~/Pictures`, `.photoslibrary`<br>`~/.ssh`, `~/.gnupg`, `~/.git`, `~/.config`<br>`~/Library/Keychains`, `~/Library/Application Support` | 기본 선택 잠금(`[-]` 표시). 절대 금지 경로는 어떤 플래그로도 해제 불가 |

### 8.2 안전 삭제 및 터미널 복구 원칙

1. **휴지통 이동 기본값(비폴백)**: `d` 키 실행 시 `trash` 크레이트의 macOS 네이티브 `NSFileManager` API로 휴지통에 이동한다. 휴지통 이동이 실패하더라도 영구 삭제로 자동 전환하지 않고 실패 사유를 그대로 보고한다.
2. **영구 삭제 이중 차단**: 영구 삭제(`std::fs::remove_dir_all`)는 대문자 `D` 또는 `--permanent` 지정 시에만 열리며, 확인 모달에 `영구 삭제 (복구 불가)` 경고를 명시한다.
3. **삭제 직전 정규화 및 TOCTOU 동일성 검증**: 사전 검증 시점에 `realpath`와 `(st_dev, st_ino)`를 기록하고, 실행 직전 심볼릭 링크 교체 여부, 부모 경로 변경 여부, `(st_dev, st_ino)` 일치 여부, 절대 금지/보호 상위 경로 여부를 재검증한다. 불일치 시 즉시 거부한다.
4. **비동기 삭제 및 용량 델타 리포트**: 삭제는 전용 백그라운드 스레드에서 수행하여 진행률과 실패 사유(`EACCES`, 사용 중 파일 등)를 집계한다. 삭제 전후 볼륨 여유 공간(`statvfs`) 변화를 요약 표시하며, Time Machine 로컬 스냅샷이나 Purgeable 공간으로 인해 즉시 반영되지 않을 수 있음을 함께 안내한다.
5. **터미널 상태 복구(Panic Hook & Signal Handler)**: 패닉이나 `SIGINT`/`SIGTERM` 수신 시에도 항상 `disable_raw_mode()` 및 `LeaveAlternateScreen`을 호출하여 터미널이 깨지지 않도록 보장한다.

***

## 9. MCP 서버 설계 (Model Context Protocol)

동일한 Rust 단일 바이너리에 `housekeeper mcp` 서브커맨드를 내장하여, 별도 런타임 설치 없이 AI 에이전트에서 리프 디렉토리 스캔과 안전 삭제 워크플로를 호출할 수 있게 한다.

### 9.1 아키텍처 및 전송 계층 (Transport)

* **전송 프로토콜**: **stdio Transport** (개행 구분 JSON-RPC 2.0 메시지). MCP 명세 `2024-11-05` 및 `2025-03-26` 기본 라이프사이클(`initialize`, `notifications/initialized`, `tools/list`, `tools/call`, `resources/list`, `resources/read`)과 호환된다.
* **경량 동기 구현 선정 근거**: 무거운 `tokio` 비동기 런타임과 `rmcp` 의존성을 도입하는 대신 `serde_json` + `BufRead` 기반 동기(Synchronous) stdin 루프로 구현한다. 이를 통해 바이너리 크기를 3.5 MB 미만, 기동 시간을 10 ms 미만으로 유지하며, 기존 `scanner` 모듈의 제한된 워커 풀을 그대로 재사용한다. 향후 확장을 고려해 Cargo Feature `mcp`(기본 활성화)로 경계를 분리한다.
* **입출력 분리 원칙**: `stdout`에는 오직 유효한 JSON-RPC 2.0 프레임만 기록한다. 모든 진행 상태, 경고, 디버그 로그는 `stderr`로만 출력한다.

### 9.2 제공 도구 (Tools) 및 리소스 (Resources)

| 도구명 | 어노테이션 | 입력 파라미터 | 반환 데이터 및 동작 |
| :--- | :--- | :--- | :--- |
| `scan_leaf_dirs` | `readOnlyHint: true`<br>`idempotentHint: true` | `path` (필수), `mode` (`smart`\|`bundle`\|`strict`), `min_size`, `top_n` (기본 50, 최대 500), `risk_filter`, `exclude` | 스캔 통계(`visited_dirs`, `visited_files`, `skipped_dirs`, `elapsed_ms`)와 정렬된 `entries` 배열 반환 |
| `inspect_dir` | `readOnlyHint: true` | `path` (필수), `top_files` (기본 10, 최대 50) | 정규화 경로, 위험도 등급, 매칭 규칙 사유, 내부 상위 대용량 항목 목록 반환 |
| `plan_delete` | `readOnlyHint: true` | `paths` (`string[]`, 필수), `method` (`"trash"`\|`"permanent"`, 기본 `"trash"`), `allow_protected` (기본 `false`) | `realpath` 검증 후 `approved`/`rejected` 분류, 예상 확보 용량 합계 계산, 1회용 `plan_id`(TTL 300초) 발급 |
| `execute_delete` | `destructiveHint: true`<br>`openWorldHint: false` | `plan_id` (필수), `confirm` (`true` 필수) | 유효한 `plan_id`에 바인딩된 경로만 재검증 후 삭제 실행, 항목별 성패 및 `statvfs` 용량 변화 반환 |

선택적 읽기 전용 리소스 (Phase 3):

* `housekeeper://rules`: 현재 활성화된 `Safe` / `Caution` / `Protected` 및 `Smart Unit` 경계 규칙을 JSON 형식으로 반환하여 AI 에이전트가 삭제 판단 전에 정책을 조회할 수 있게 한다.

### 9.3 AI 에이전트 안전장치 (Defense-in-Depth) 및 신뢰 경계

* **신뢰 경계 분리**: `confirm: true` 파라미터 자체는 LLM이 채워 보낼 수 있으므로 서버가 실제 사용자 클릭 여부를 증명할 수 없다. 실제 사용자 승인 UI 제공 책임은 **MCP 호스트(IDE/CLI 에이전트)**에 있으며, **서버의 검증 범위**는 아래 4가지 기술적 제어로 한정된다.

1. **2단계 확인 강제(2-Phase Confirmation)**: AI 에이전트가 단 한 번의 호출로 파일을 지울 수 없도록 `plan_delete`(사전 검증·식별자 캡처 및 요약 반환) -> 호스트 에이전트에서의 사용자 확인 -> `execute_delete(plan_id, confirm: true)` 순서를 강제한다.
2. **서버 기동 플래그 하드 락(Hard Lock)**: LLM이 프롬프트 인젝션이나 오판으로 `method: "permanent"` 또는 `allow_protected: true`를 전달하더라도, 서버가 호스트 설정에서 `--allow-permanent` / `--allow-protected` 플래그로 기동되지 않았으면 해당 요청을 즉시 거부한다.
3. **절대 금지 경로 및 보호 상위 경로 우회 불가**: `/`, `$HOME`, `/Users`, `/System` 등 절대 금지 경로와 그 상위 경로는 어떠한 기동 플래그로도 승인되지 않는다.
4. **세션 한정 1회용 `PlanStore` 및 `(st_dev, st_ino)` 바인딩**: 발급된 `plan_id`는 메모리 내 `PlanStore`에만 300초 동안 보관되며 `execute_delete` 호출 시 즉시 소진(Single-Use)된다. 계획에 각 대상의 `(st_dev, st_ino)`를 바인딩하여 실행 전 심볼릭 링크 교체나 파일/디렉토리 변경이 감지되면 즉시 거부한다.

### 9.4 MCP 클라이언트 연동 예시 (`mcp_config.json`)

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

> 참고: 영구 삭제나 보호 경로 접근은 보안상 기본 비활성화되어 있으므로, 반드시 필요한 경우에만 `"args"`에 `"--allow-permanent"` 등을 명시적으로 추가한다.

***

## 10. 권한 및 배포/릴리즈 전략 (Permissions & GitHub Release Strategy)

### 10.1 TCC 권한 상속 및 호스트별 검증 절차

* CLI 바이너리는 자신을 실행한 터미널 앱(MCP 모드에서는 호스트 IDE 또는 CLI 에이전트 프로세스)의 `Full Disk Access` 권한을 그대로 상속받아 별도 코드 서명이나 런타임 설정이 불필요하다.
* 터미널과 MCP 호스트는 서로 다른 TCC 주체로 관리되므로, 각각 `~/Library/Mail` 또는 `~/Library/Caches` 스캔 시 `skipped_dirs` 건수를 확인해 권한 부여 여부를 개별 검증한다.
* `EACCES`/`EPERM`(TCC 거부 또는 SIP 보호) 오류가 발생하면 크래시 없이 해당 디렉토리를 건너뛰고 헤더(또는 MCP 응답의 `skipped_dirs`)에 건수를 표시한다.

### 10.2 로컬 빌드 및 설치

`Cargo.toml`의 릴리즈 프로파일을 최적화하여 초경량 단일 바이너리를 생성한다.

```toml
# 릴리즈 빌드 최적화: 바이너리 크기 축소 및 실행 속도 향상
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
strip = true
panic = "abort"
```

```bash
# 로컬 릴리즈 빌드 및 ~/.cargo/bin/housekeeper 설치
cargo install --path .
```

### 10.3 GitHub Actions 릴리즈 자동화 (`.github/workflows/release.yml`)

* `v*` 태그 푸시 시 `macos-latest` (`arm64`) 러너에서 다음 절차를 자동 실행한다.
  1. `cargo test --release` 및 `cargo build --release --target aarch64-apple-darwin`
  2. `housekeeper-<version>-aarch64-apple-darwin.tar.gz` 패키징 및 `shasum -a 256` 체크섬 생성
  3. GitHub Releases에 아티팩트 및 체크섬 파일 업로드

***

## 11. 모듈 아키텍처 및 핵심 데이터 모델 (Module Architecture & Data Models)

```text
housekeeper/
├── Cargo.toml
├── .github/
│   └── workflows/
│       └── release.yml
├── src/
│   ├── main.rs              # 진입점, TTY/MCP 분기, 패닉 훅/시그널 처리
│   ├── cli.rs               # clap CLI 인자/서브커맨드(mcp) 정의 및 크기 파싱
│   ├── model.rs             # 핵심 데이터 구조체 및 열거형
│   ├── scanner/
│   │   ├── mod.rs           # ParallelWalker (crossbeam-deque) 및 Top-N 힙 관리
│   │   ├── bulk_macos.rs    # macOS getattrlistbulk(2) 64 KB 버퍼 리더
│   │   ├── fallback.rs      # ENOTSUP 시 POSIX read_dir + lstat 폴백
│   │   └── hardlink.rs      # 샤딩된 (dev, ino) 중복 제거기
│   ├── rules/
│   │   ├── mod.rs           # 3단계 위험도 분류기 및 Smart/Bundle 경계 판정
│   │   └── defaults.rs      # 기본 Safe/Caution/Protected 및 Smart Unit 규칙
│   ├── inspector.rs         # 선택 디렉토리 내부 상위 5~10개 파일 지연 로더
│   ├── deleter.rs           # realpath 검증, 휴지통/영구 삭제, 용량 델타 측정
│   ├── mcp/                 # Cargo feature "mcp" 기반 stdio JSON-RPC 2.0 서버
│   │   ├── mod.rs           # stdin/stdout 루프 및 라이프사이클 디스패치
│   │   ├── protocol.rs      # JSON-RPC 2.0 요청/응답/에러 프레임 타입
│   │   ├── handlers.rs      # 4개 도구 및 리소스 핸들러
│   │   └── plan_store.rs    # TTL 300초 1회용 DeletePlan 저장소
│   └── tui/
│       ├── mod.rs           # 이벤트 루프 및 15 Hz 렌더링 쓰로틀링
│       ├── state.rs         # 커서, 선택 집합(HashSet), 필터, 모달 상태
│       └── view.rs          # ratatui 테이블, 인스펙터, 확인 모달 렌더링
└── tests/
    ├── scanner_integration.rs  # 임시 디렉토리 기반 strict/bundle/smart 및 링크 테스트
    └── mcp_integration.rs      # stdio 파이프 기반 2단계 삭제 및 권한 락 테스트
```

### 11.1 핵심 데이터 모델 (`src/model.rs`)

```rust
use std::path::PathBuf;
use std::time::Duration;

/// 리프 디렉토리의 삭제 위험도 분류
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    /// 재생성 가능한 빌드 산출물 및 캐시
    Safe,
    /// 재다운로드 비용이 크거나 수동 확인이 필요한 경로
    Caution,
    /// OS 무결성 및 사용자 중요 데이터 (기본 선택 잠금)
    Protected,
}

/// 리프 디렉토리 탐지 모드
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafMode {
    /// 하위 디렉토리가 없는 실제 말단 디렉토리 (findBigDir.sh 호환)
    Strict,
    /// macOS 번들/패키지를 단일 리프로 취급
    Bundle,
    /// node_modules, DerivedData 하위 등 실용 단위를 가상 리프로 취급
    Smart,
}

/// 스캔 실행 옵션
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// 스캔 시작 루트 경로 (정규화 전 사용자 입력 경로 포함)
    pub root_path: PathBuf,
    /// 리프 디렉토리 판정 방식
    pub mode: LeafMode,
    /// 결과에 포함할 최소 할당 용량(바이트)
    pub min_allocated_bytes: u64,
    /// 메모리에 유지할 상위 결과 최대 개수
    pub top_n_limit: usize,
    /// 병렬 워커 스레드 수 (APFS 락 경합 방지를 위해 4~8 권장)
    pub max_workers: usize,
    /// 스캔에서 제외할 절대 경로/패턴 목록
    pub excluded_patterns: Vec<String>,
}

/// 단일 리프 디렉토리 스캔 결과 항목
#[derive(Debug, Clone)]
pub struct LeafEntry {
    /// 정규화된 절대 경로
    pub path: PathBuf,
    /// 실제 디스크 할당 크기 합계(바이트)
    pub allocated_bytes: u64,
    /// 논리적 파일 크기 합계(바이트)
    pub logical_bytes: u64,
    /// 포함된 일반 파일 개수
    pub file_count: u64,
    /// iCloud Dataless로 제외된 파일 개수
    pub dataless_count: u64,
    /// 최종 수정 시각(Unix Epoch 초)
    pub modified_epoch_secs: i64,
    /// 규칙 엔진이 판정한 위험도 등급
    pub risk_level: RiskLevel,
    /// 매칭된 규칙 설명 (예: "Xcode DerivedData")
    pub rule_reason: Option<&'static str>,
}

/// TUI 쓰로틀링 전송용 진행률 스냅샷
#[derive(Debug, Clone)]
pub struct ScanProgress {
    /// 누적 탐색 디렉토리 수
    pub visited_dirs: u64,
    /// 누적 탐색 파일 수
    pub visited_files: u64,
    /// 권한 부족(EACCES/EPERM) 등으로 건너뛴 디렉토리 수
    pub skipped_dirs: u64,
    /// 현재까지 수집된 상위 리프 디렉토리 목록(용량 내림차순)
    pub top_entries: Vec<LeafEntry>,
    /// 스캔 경과 시간
    pub elapsed: Duration,
    /// 스캔 완료 여부
    pub is_finished: bool,
}

/// MCP 서버 기동 시 고정되는 권한 제한 설정
#[derive(Debug, Clone, Copy)]
pub struct McpServerConfig {
    /// 영구 삭제 도구 실행 허용 여부 (기본 false, 휴지통 이동만 허용)
    pub allow_permanent: bool,
    /// Protected 등급 경로 삭제 계획 허용 여부 (기본 false)
    pub allow_protected: bool,
}

/// 삭제 실행 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteMethod {
    /// macOS 휴지통 이동 (기본값, 복구 가능)
    Trash,
    /// 영구 삭제 (복구 불가)
    Permanent,
}

/// 삭제 계획 발급 시점의 대상 동일성 식별 정보 (TOCTOU 방어용)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetIdentity {
    /// 정규화된 절대 경로
    pub path: PathBuf,
    /// 디바이스 식별자(st_dev)
    pub dev: u64,
    /// inode 번호(st_ino)
    pub ino: u64,
}

/// MCP plan_delete가 발급하고 execute_delete가 1회 소진하는 검증 완료 삭제 계획
#[derive(Debug, Clone)]
pub struct DeletePlan {
    /// 1회용 계획 식별자
    pub plan_id: String,
    /// realpath 정규화, 보호 규칙 및 (st_dev, st_ino)가 바인딩된 삭제 대상 목록
    pub approved_targets: Vec<TargetIdentity>,
    /// 바인딩된 삭제 방식 (실행 시 변경 불가)
    pub method: DeleteMethod,
    /// 예상 확보 용량 합계(바이트)
    pub estimated_bytes: u64,
    /// 만료 시각(Unix Epoch 초, 발급 후 300초)
    pub expires_at_epoch_secs: i64,
}
```

***

## 12. 단계별 개발 로드맵 (Phased Roadmap)

| 단계 | 목표 | 핵심 산출물 |
| :--- | :--- | :--- |
| **Phase 1 (MVP)** | `findBigDir.sh`를 대체하는 초고속 스캔 및 `Space` 선택/휴지통 삭제 확보 | Cargo 스캐폴딩, `scanner`(`getattrlistbulk` + POSIX 폴백 + 병렬 워커 풀), `ratatui` TUI 목록, `Space` 다중 선택, `d` 휴지통 이동 확인 모달, `--plain` 출력 모드, 핵심 통합 테스트 |
| **Phase 2 (안전성, 실용성 및 MCP)** | 개발 머신 정리의 정확도·안전장치 완성 및 AI 에이전트 연동 | 3단계 `rules` 엔진(`Safe`/`Caution`/`Protected`), `bundle` 및 `smart` 모드(`m` 전환), 인라인 상위 파일 인스펙터(`i`), 실시간 필터(`/`), Finder 열기(`o`), 영구 삭제(`D`) 및 확보 용량 델타 리포트, `housekeeper mcp`(stdio JSON-RPC 2.0, 4개 핵심 도구, 2단계 `plan_id` 저장소, stdio 통합 테스트) |
| **Phase 3 (최적화 및 릴리즈)** | 성능 검증 및 개인용 GitHub 릴리즈 파이프라인 구축 | `~/findBigDir.sh` 대비 벤치마크, 사용자 정의 `~/.config/housekeeper/config.toml`(제외 경로/규칙), `housekeeper://rules` MCP 리소스 및 클라이언트 연동 가이드, `.github/workflows/release.yml` (`aarch64-apple-darwin` 아티팩트), `README.md` |

***

## 13. 리스크 및 대응 전략 (Risks & Mitigations)

| 리스크 | 영향 | 대응 전략 |
| :--- | :--- | :--- |
| `getattrlistbulk(2)` `unsafe` 파싱 메모리 오류 및 정렬 버그 | 세그멘테이션 폴트 또는 잘못된 파일 크기 계상 | 버퍼 오프셋/길이 경계 검사 엄격 적용, `ENOTSUP` POSIX 폴백 엔진과 결과 교차 검증 테스트 수행 |
| APFS 로컬 스냅샷 및 Purgeable 공간으로 인한 용량 반영 지연 | 삭제 직후 디스크 여유 공간이 즉시 늘어나지 않은 것처럼 보임 | 삭제 전후 `statvfs` 델타와 함께 Time Machine 스냅샷 점유 가능성을 결과 메시지에 안내 |
| 오삭제 사고 | 사용자 문서, 인증 키, 활성 프로젝트 소스 손실 | 휴지통 이동 기본값 고정, `LOCK` 보호 경로 기본 선택 차단, 영구 삭제(`D`) 별도 키 및 확인 모달 강제, 실행 직전 `realpath` 재검증 |
| AI 에이전트 오호출 또는 프롬프트 인젝션으로 인한 비의도적 삭제 및 `stdout` 오염 | 사용자 동의 없는 삭제 실행 또는 MCP JSON-RPC 프레임 파손 | `plan_delete` -> `execute_delete(plan_id)` 2단계 확인, 기본 휴지통 고정, 서버 기동 플래그 기반 권한 하드 락, 진단 로그 `stderr` 전용 분리 |
| 패닉 또는 강제 종료 시 터미널 상태 깨짐 | raw mode 잔류로 셸 입력/출력 비정상 | 진입 직후 패닉 훅과 시그널 핸들러(`SIGINT`/`SIGTERM`)를 등록하여 대체 화면 및 raw mode 무조건 복구 |
| 터미널 Full Disk Access 미부여로 인한 일부 경로 누락 | `~/Library` 등 주요 캐시 경로 탐색 누락 | `EACCES`/`EPERM` 발생 시 중단 없이 건너뛰고 헤더(또는 MCP 응답)에 건너뛴 건수를 노출하여 권한 설정 필요성을 인지시킴 |
