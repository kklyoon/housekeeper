# Housekeeper PRD 검토 및 반영 방침

- 최초 검토 대상은 PRD v2.1이며, 후속 반영 상태는 [PRD v2.2](PRD.md)와 현재 구현을 기준으로 확인했다.
- 갱신일 2026-12-20
- 검토 기준: 삭제 안전성, 스캔 정확성, MCP 승인 경계, 인터페이스 일관성 및 검증 가능성

본 문서는 초기 PRD 리뷰 지적 사항을 실제 구현 코드(`src/rules`, `src/deleter.rs`, `src/scanner`, `src/mcp`, `src/tui`)와 대조하여 판정(채택/조건부 채택/부분 채택)하고, 후속 반영 방침과 수용 기준을 기록한다.

---

## 1. 우선 해결할 사항 (높음)

| 우선순위 | 위치 | 발견 사항 | 판정 | 구현 대조 및 반영 방침 |
| :--- | :--- | :--- | :--- | :--- |
| 높음 | [§8.1](PRD.md#L273) | `**/node_modules` SAFE 규칙과 `~/Documents`, `~/.ssh` 등 보호 경로가 겹칠 수 있다. `/Library`와 `~/Library`는 서로 다른 경로다. | **전면 채택** (실제 보완 필요) | 최초 검토 당시 `src/deleter.rs`는 보호 경로 자체만 차단했고, 상위 경로(`~/Library`, `/Users` 등) 삭제를 막지 못한다. 당시 `src/rules/mod.rs`에서는 프로젝트 산출물 규칙이 `~/Library/Keychains`, `~/Library/Application Support`, `~/Library/Mail`, `~/Library/Messages`보다 먼저 평가됐다. **조치**: 보호 경로의 상위 디렉토리 삭제 차단 추가, 민감 보호 경로를 프로젝트 산출물 규칙보다 상위로 고정, `/Library`와 `~/Library` 구분 명문화. |
| 높음 | [§8.2](PRD.md#L293) | `realpath` 검사 후 삭제 전까지 경로가 교체(TOCTOU)될 수 있다. | **조건부 채택** (실용 절충) | macOS 휴지통 API(`NSFileManager.trashItem`)는 경로 기반이므로 커널 수준 `unlinkat` 재귀 삭제기를 직접 구현하는 것은 개인용 도구 범위에서 과도하다. **조치**: 계획 및 사전 검증 시점의 `(st_dev, st_ino)`를 기록하고, 삭제 직전 심볼릭 링크 여부(`symlink_metadata`)와 `(dev, ino)` 동일성을 재검증해 불일치 시 즉시 거부한다. |
| 높음 | [§9.3](PRD.md#L326) | `plan_id`와 `confirm: true`만으로 실제 사용자 승인을 증명할 수 없다. | **전면 채택** | MCP 구조상 `confirm: true`는 LLM이 스스로 전달할 수 있어 서버가 실제 사용자 클릭을 증명할 수 없다. **조치**: 호스트(IDE/CLI 에이전트)의 사용자 확인 책임과 서버의 기술적 검증 범위(2단계 계획, 기동 플래그 하드 락, `(st_dev, st_ino)` 바인딩, 만료·재사용·변조 거부)를 PRD와 코드에 명확히 분리한다. |
| 높음 | [§8.1](PRD.md#L273) | `Xcode Archives`와 모든 `node_modules`를 SAFE로 분류하면 배포 기록이나 수정된 의존성이 일괄 선택될 수 있다. | **전면 채택** (일부 절충) | 최초 검토 당시 `.photoslibrary`는 번들로만 등록되어 `~/Pictures` 밖에서 `Caution`으로 분류됐다. **조치**: `.photoslibrary`는 위치 무관하게 `Protected`로 보호한다. 배포 기록/`dSYM`을 포함한 `Xcode/Archives`는 `Caution(WARN)`으로 하향한다. `node_modules`는 형제 락파일(`package-lock.json`, `yarn.lock`, `pnpm-lock.yaml`, `bun.lock`, `bun.lockb`) 존재 시 `SAFE`, 미존재 시 `WARN`으로 판정한다. |

---

## 2. 추가 명확화 (중간 / 낮음)

| 우선순위 | 위치 | 권고 사항 | 판정 | 구현 대조 및 반영 방침 |
| :--- | :--- | :--- | :--- | :--- |
| 중간 | [§4–5](PRD.md#L95) | 가상 리프의 하위 합산, 중첩 경계, 병렬 완료 시 집계 방법 및 여러 결과에 걸친 하드 링크 용량 귀속 의미를 정의한다. | **채택** (문서화) | `src/scanner/mod.rs`는 바깥쪽 가상 리프를 우선하여 중복 집계를 이미 차단한다. **조치**: 바깥쪽 우선 규칙과 병렬 탐색 시 하드 링크가 먼저 방문한 리프에만 귀속되어 표시값이 달라질 수 있으며 단독 삭제 시 즉시 공간이 회수되지 않을 수 있음을 PRD에 명문화한다. |
| 중간 | [§1.1](PRD.md#L17), [§6](PRD.md#L159) | `findBigDir.sh` 호환 범위(`du` 디렉토리 블록, 기본 상위 100개 vs `--top 200`, 용량 단위, 출력 형식)를 명시한다. | **채택** (문서화) | 실측 비교에서 `du -sh`(Binary 1024, 디렉토리 블록 포함, 하드 링크 중복 계상, 상위 100개)와 `housekeeper --plain`(SI 1000, 파일 할당 블록, 전역 중복 제거, 기본 `--top 200`)의 차이가 확인되었다. **조치**: 호환 대상이 리프 판별 기준임을 명시하고 차이점을 표로 정리한다. |
| 중간 | [§2](PRD.md#L53) | 성능 목표에 장비, 파일 트리, 캐시 상태, 반복 횟수 및 측정 통계를 명시하고 TUI 시작과 MCP 초기화 시간을 분리한다. | **경량 채택** | README에 기록된 실측 기준(`housekeeper/target`, 1,301 dirs / 4,809 files, `69 ms`, `1.4 MB`)이 확보되어 있다. **조치**: Apple Silicon 내장 NVMe 환경, Warm/Cold 구분, TUI 시작·MCP `initialize`·스캔 시간 분리 측정 기준을 간결하게 추가한다. |
| 중간 | [§10.1](PRD.md#L354) | TCC 접근 권한 검증 절차 및 접근 실패 시 동작을 터미널과 MCP 호스트별로 정의한다. | **부분 채택** | 터미널 및 MCP 호스트별 권한 차이와 SIP(`EPERM`) 건너뛰기 동작 명문화는 타당하다. 다만 기존 리뷰가 참조한 Apple 문서(`accessing-files-from-the-macos-app-sandbox`)는 App Sandbox 앱 전용이므로 비샌드박스 CLI/TCC 맥락에는 제외한다. |
| 낮음 | [§1.2](PRD.md#L34), [§2](PRD.md#L53) | 바이너리 크기 목표를 3 MB 또는 3.5 MB 중 하나로 통일한다. | **채택** (오타 수정) | PRD v2.1에는 `3 MB 미만`과 `3.5 MB 미만`이 혼재했다. **조치**: 실측 `1.4 MB`를 기준으로 `3.5 MB 미만`으로 통일한다. |
| 낮음 | [§7.2](PRD.md#L249) | `Esc`의 상태별 동작과 모드 전환·재스캔 시 선택 유지 또는 해제 규칙을 정한다. | **채택** (문서화) | `src/tui/mod.rs`에 상태별 `Esc` 처리(일반 종료, 검색 초기화, 도움말 닫기, 모달 취소), `m` 모드 전환 시 선택 해제, `r` 재스캔 시 선택 유지가 구현되어 있다. **조치**: 현재 동작을 PRD §7.2에 정확히 반영한다. |

---

## 3. 수용 기준 체크리스트 (Acceptance Criteria)

- [x] 절대 금지 경로(`/`, `$HOME`, `/Users`, `/System` 등) 및 보호 경로 자체 삭제를 차단한다. (`tests/deleter_integration.rs`)
- [x] 기본 정책에서 고정 보호 경로의 상위 디렉토리(`~/Library` 등)를 차단하고, SAFE 규칙과 민감 보호 경로가 겹칠 때 보호 정책을 우선 적용한다. (`src/rules/mod.rs`, `tests/deleter_integration.rs`, `tests/mcp_integration.rs`)
- [x] 삭제 대상의 중복·상하위 중첩, 심볼릭 링크 교체, 계획 재사용 및 계획 발급 후 `(st_dev, st_ino)` 변경 거부를 테스트한다. (`tests/deleter_integration.rs`, `tests/mcp_integration.rs`)
- [x] 휴지통 이동 실패 시 영구 삭제로 자동 전환되지 않음을 테스트한다. (`tests/deleter_integration.rs`)
- [x] 심볼릭 링크 루프를 따라가지 않는 동작을 테스트한다. (`tests/scanner_integration.rs`)
- [x] 운영체제 난수로 계획 ID를 발급하고, 만료된 계획 실행 요청을 거부한다. 단위 테스트에서 대기 없이 만료 시각을 설정해 거부와 재사용 차단을 검증한다. (`src/mcp/plan_store.rs`)
- [x] 읽기 권한을 제거한 임시 디렉토리에서 스캔이 계속되고 `skipped_dirs`가 증가하는지 확인한다. (`tests/scanner_integration.rs`)
- [x] Dataless 메타데이터를 모의한 테스트에서 파일 용량 제외, 파일 건수 집계, 디렉토리 건너뛰기를 확인한다. (`src/scanner/mod.rs`)
- [ ] 실제 macOS TCC 환경의 `EPERM`과 iCloud Dataless 항목에서 같은 동작을 확인한다.
- [x] MCP 버전 협상, 알림 무응답, 오류 프레임 및 `stdout` 순수 JSON-RPC 분리를 테스트한다. (`tests/mcp_integration.rs`)
- [x] 고정 테스트 트리에서 `strict` 결과를 기준 규칙과 비교하고, `bundle`·`smart` 집계와 하드 링크 중복 제거 결과를 확인한다. (`tests/scanner_integration.rs`)

---

## 4. 반영 상태 및 결론

PRD v2.2에 스크립트 호환 범위, 삭제 직전 재검증, MCP 호스트의 승인 책임을 명시했다. `plan_id`에 운영체제 난수를 적용했고, 발급 후 300초 만료 조건은 단조 시계로 검사한다.

경로와 대상 동일성 재검증으로 일부 교체를 감지한다. 마지막 검증과 경로 기반 삭제 호출 사이에는 경쟁 조건(TOCTOU)이 남는다.
