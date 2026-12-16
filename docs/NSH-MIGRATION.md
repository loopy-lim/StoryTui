# NSH 스토리 엔진 이행 기록

## NSH 0.10.0 · 현재 실행 경로

`apps/story-nsh/nsh.json`의 `entry`는 `App.tsx`다. `rust: "."`은 화면 루트가 아니라 `src/native` 모듈을 등록한다. TSX가 네이티브 뷰와 입력·패널 상태를 관리하고, `src/bridge.rs`는 Rust 엔진에 명령을 전달하고 키를 제외한 상태를 돌려준다. `cargo run -p story-nsh`도 NSH CLI로 같은 앱을 연다.

Linux GTK에서 채팅·소설·시네마 전환, 한글 전송과 저장을 확인했다. `scripts/test-nsh-tsx.sh`는 임시 데이터로 앱을 연다. `cargo test`의 `tests/reference/` 화면 테스트는 이전 구현의 회귀 검사용이며 TSX 검증과 별개다. 아래 0.9.0 기록은 이전 구현의 결과이며 새 버전의 모바일 실행을 보증하지 않는다.

## Phase 0 — 조사 결과

- `crates/story-model/src/{director,state,pack,history,view}.rs`: `DirectorPlan`에는 이미 장면 목표, 비트, 감정선, 복장, 주변 상황, 공개/비공개 사실, 충돌 검사, 패치와 선택지가 있다. `CharacterState`는 관계·감정·지식의 권위 있는 상태다. `StoryPack`은 설정과 규칙의 입력이고, `HistoryEntry`의 본문은 `narration` 문자열이다. `AppViewModel`은 현재 턴의 투영이며 NSH `HistoryBlock`은 오프닝과 과거 턴을 별도로 복사한다. 어느 쪽도 미디어 재생 기록이 아니다.
- `story-core/src/{engine,engine_cmd,director}.rs`: `reduce`가 `EngineCommand`를 받아 다음 `EngineState`와 `EngineEffect`를 만든다. Director 계획 검증과 패치 모의 적용은 Writer 요청보다 앞선다. Writer의 `Chunk`는 미확정 텍스트이며 `WriterFinish`만 최종 검사를 받는다. 영어 초안은 번역 대기 중 보류되고 번역 실패 시 원문으로 복구된다. 두 단계 집필과 영어 우선 번역은 별개 경로다. `director_writer_engine.rs`, `translation.rs`, `reduce.rs`가 회귀 기준이다.
- `story-provider/src/provider.rs`: 내장·Mock·OpenAI 호환 구현이 `LlmProvider`를 공유한다. 내장은 Director/Writer를 지원하지만 번역은 지원하지 않는다. 모델별 endpoint, 큐, 상주 메모리 조정은 별도 과제다. [문맥 관리](CONTEXT-MANAGEMENT.md)의 고정 접두부, 동적 기억 순서, 출력 예약을 유지한다. 에셋 목록을 프롬프트에 추가하지 않는다.
- `story-persistence`의 `PackLoader`, `SaveStore`, 체크섬과 원자적 쓰기를 재사용한다. 이행 전 NSH는 슬롯을 화면에서 반복해서 읽고 두 호스트가 저장 봉투를 중복 조립했다. `story-import/src/charx.rs`는 카드, 아바타, 배경, `module.risum` 로어와 카드가 참조하는 추가 미디어를 처리한다. `story-tts`의 say/OpenAI 구현은 합성기이며 장면 재생기가 아니다.
- `story-tui`가 화면·입력을, `apps/storytui/src/host.rs`가 효과 실행·재시도·진단·모델 선택을 담당한다. `apps/story-nsh/src/store.rs`는 세션과 취소 토큰을 보관하지만 이전에는 단일 생성만 호출하고 나머지 세 효과는 실패 처리했다. 두 호스트에 중복된 실행 책임부터 이전한다.

### NSH 범위

`apps/story-nsh/Cargo.toml` 및 `Cargo.lock`을 0.6.1에서 0.9.0으로 올렸다. 설치 CLI도 0.9.0이다. 앱의 최소 Rust는 1.97이며 공통 코어의 선언은 변경하지 않았다. `nav_page()`의 반환형은 `NavPage`다. 세 페이지를 전환했다. 0.9.0 소스에서 `image`, `video`, `audio_available`, `audio_player`, 가상화 `list`를 확인했다. API 존재는 코덱이나 모든 백엔드의 재생 지원을 보증하지 않는다.

직접 실행 바이너리는 Linux GTK, macOS AppKit, Windows Win32를 선택한다. `nsh run --help`에는 iOS, Android, `tui`, `web`도 있다. 데스크톱 의존성의 `term`은 터미널 에뮬레이터 컴포넌트이지 TUI 실행 백엔드가 아니다. Rust 앱의 각 호스트 빌드와 한글 입력·이미지·재생은 개별 검증 대상이다.

스토리 엔진은 에셋 선택, 순서, 버전 고정, 취소와 대체 설명을 결정한다. 공통 재생 제어와 기능 조회가 부족하면 NSH 공통 계층에 기존 호출과 호환되는 선택적 확장을 제안한다. 디코딩, 오디오 포커스, 터미널 이미지 프로토콜은 각 백엔드 책임이다. 이번 변경은 NSH 자체를 수정하지 않는다.

## 구현 순서와 종료 조건

1. **Runtime — 진행 중.** `story-runtime`에 네 가지 생성 단계 실행과 스트림 소비를 분리했다. 두 호스트가 동일한 이벤트 펌프를 사용한다. NSH 설정에서 단일 생성(기본), 감독 계획 후 집필, 서버의 영어 집필 후 번역을 선택한다. 세션 생성·복원 시 적용하고, 진행 중 설정 변경은 다시 열 때 적용한다. 임시 텍스트는 저장하지 않는다. 현재 동등성 범위와 남은 항목은 아래 표를 따른다. 비대화형 CLI는 보존하고 동등성 확인 뒤에만 Ratatui/Crossterm을 제거한다.
2. **Asset foundation — 진행 중.** NSH 파일 선택기에서 JSON·PNG·CHARX를 가져오고, 카드 바이트의 해시로 팩을 구별한다. 임시 디렉터리에서 검증을 마친 뒤에만 서재에 추가한다. `story-assets`는 팩별 `assets/index.json`과 `assets/objects/<SHA-256>`을 관리한다. 대표 이미지와 배경, 사용자가 추가한 파일을 등록한다. 갤러리에서 설명·태그를 수정해도 원본 메타데이터는 남는다. CHARX 추가 미디어는 최대 128개, 개별 32 MiB, 합계 128 MiB로 제한한다. 외부 URL은 내려받지 않는다. 경로 탈출·링크·형식 불명 파일은 제외한다. 추출기와 저장소의 형식 범위는 다르다. 저장소가 받아들이지 않는 형식이나 손상된 이미지는 보고서에 기록한다. 미참조 ZIP 파일은 등록하지 않는다.
3. **Scene timeline — 진행 중.** `HistoryEntry.media`는 기존 저장에서 생략된다. `Some([])`은 선택 결과 없음, 채워진 목록은 문단 번호·에셋 ID·해시·대체 설명·숨김 상태를 뜻한다. `SetTurnMedia`가 최신 이력 ID와 생성 ID를 검사해 체크포인트에 반영한다. NSH는 새 턴의 첫 32개 문단에서 최대 2개의 삽화를 고르고 최근 3턴의 이미지는 피한다. 복원할 때는 검색하지 않는다. 갤러리에서 최신 턴의 특정 문단에 직접 삽화를 넣거나 교체할 수 있고 본문에서 숨기거나 다시 표시할 수 있다. 본문 교체 시 기존 삽화를 무효화한다. 장면 전환·오디오 큐는 남았다.
4. **Retrieval — 진행 중.** `story-assets::rank`는 실제 문단의 태그·행동·감정과 인물·장소·플래그·복장 제약을 검사한다. 최근 표시한 해시를 제외하며 일치하지 않으면 빈 목록을 반환한다. 다음 단계에서 선택적 VLM·임베딩·재정렬과 로컬 피드백을 비교한다. 오삽입·누락·반복, 순위 품질과 지연을 실측하기 전 모델을 필수화하지 않는다.
5. **Presentation — 진행 중.** 같은 이력을 독서·채팅·비주얼 노벨로 투영한다. 비주얼 노벨은 기본 배경과 최근 턴을 보이고 이전 장면을 펼칠 수 있다. 인물 레이어와 장면별 전환은 남았다. 긴 이력 가상화, 키·캐시 한도, 미디어 미지원 환경의 텍스트 대체와 플랫폼별 입력을 검증한다.
6. **Multimedia — 진행 중.** 갤러리에서 해시 검증 후 NSH `audio_player`, `video`, `load_sound`를 사용한다. 실제 출력·코덱·플랫폼 권한은 미검증이다. BGM·SFX·Voice·영상·애니메이션의 재생/중지/복원 수명과 모델별 자원 제한을 검증한 뒤 선택적 생성 제공자를 연결한다.

## Phase 1 — 기능 동등성

| 영역 | 이번에 연결한 동작 | 남은 차이 |
|---|---|---|
| 플레이 | 생성 중 다시 생성·취소, 연결 실패·로딩·시간 초과 시 1회 자동 재시도 후 수동 전환, 설정 서버 상태 재확인, 최초 시작 인사 선택, 새 게임 확인, 되돌리기, 선택지 새로 뽑기 | 다른 서버 자동 탐색, 대체 인사의 저장·복원 |
| 집필 | 이어쓰기, 인물끼리 대화, 행동 제안, 이전·다음 버전 전환, 두 UI의 `@이름:` 대상 지정 규칙 통합, 잘린 문장 자동 연장·빈 보조 결과 1회 재호출 | 실모델에서 중단·복구 검증 |
| 기록 | 체크포인트 유무에 따른 삭제 및 확인, 여러 줄 본문 편집, 인물·기억 조회, 능력치 변화, 로어북 항목 켜기·끄기, 내용 수정과 기존 `lorebook.toml`에 명시적 저장, 화면 크기 변경 중 본문 초안 유지 | 장기 분기 보존, 실제 기기 회전 검증 |
| 모델 | 같은 서버의 감독·집필·선택지 재생성·번역 모델 ID 선택. 공란이면 기본 모델 사용. 설정에서 지정한 서버의 상태·모델 목록 조회. 기록 화면에서 macOS 로컬 낭독 또는 명시적으로 선택한 서버 합성 | 역할별 서버 분리, 프로필 관리, 실기 음성 검증 |
| 저장 | 두 호스트의 스냅샷 생성·복원 검증 및 슬롯 목록 공유. NSH는 읽기·쓰기를 `SaveQueue`에서 순차 수행하고 다른 팩을 포함해 사용 중인 수동 슬롯의 덮어쓰기를 확인 | 여러 프로세스의 동시 쓰기 잠금, 모바일 백그라운드 종료 검증 |

자동 저장을 열 수 없을 때 ‘최근 자동 저장 백업 열기’는 `.bak`, `.bak.1`, `.bak.2` 중 체크섬·팩·버전이 맞는 첫 백업을 읽는다. 이 동작만으로는 원본을 덮어쓰지 않는다.

Linux PTY에서 `nsh run apps/story-nsh --target tui`로 서재, 키보드로 팩 열기, 내장 엔진 첫 턴의 한국어 본문·선택지 표시를 확인했다. NSH 0.9.0 터미널은 `Command::PickFiles`를 구현하지 않아 응답이 오지 않는다. 이 호스트에는 파일 선택 버튼을 노출하지 않는다. CLI 가져오기는 유지한다. 한국어 문장을 붙여넣고 보내기 버튼을 눌러 2턴 본문과 자동 저장 파일 생성을 확인했다. 한글 IME 조합 입력, 키보드만으로 전체 동선 이용, 미디어 출력은 미검증이다.

Android ARM64는 Linux에서 NDK 29.0.14206865의 API 26 도구로 `cargo check --locked -p story-nsh --lib --target aarch64-linux-android`를 통과했다. Rust 라이브러리 검사이며 APK 링크·설치·실행 검증은 아니다.

자동 저장의 논리 이름은 코어에서 계속 `autosave`다. 두 대화형 호스트는 파일 이름으로 `autosave-<story_id의 SHA-256 앞 32자리>.json`을 쓴다. 새 파일이 없을 때만 기존 `autosave.json`의 팩 ID·버전·스키마와 체크섬을 검증해 복원한다. 기존 파일은 이동하거나 삭제하지 않는다. NSH에서 팩별 자동 저장이 손상됐거나 버전이 다르면 자동 생성을 시작하지 않고 수동 불러오기와 새 게임 확인을 제공한다. 이전 앱 버전은 새 파일을 자동으로 찾지 못한다. 수동 슬롯 이름과 세이브 스키마는 그대로다. NSH 저장 대기열은 앱 인스턴스당 하나이며 최대 8개 대기 요청을 받는다. 대기열이 꽉 차면 실패를 알리며 저장 완료로 표시하지 않는다. 작업자 연결 끊김과 대기열 포화를 구분하고, 패닉이 unwind되는 빌드에서는 한 작업의 패닉 이후에도 다음 요청을 처리한다.

## 검증 범위

`apps/story-nsh/tests/writing.rs`가 내장 제공자로 행동 제안 후 명시적 전송, 이어쓰기, 편집, 삭제, 버전 전환, 되돌린 뒤 다시 열기와 새 게임을 검증한다. `e2e.rs`에서 다른 팩의 슬롯 덮어쓰기 취소, `session_lifetime.rs`에서 HTTP 오류 후 수동 재시도 및 번역 모델 ID를 확인한다. `crates/story-runtime/tests/saves.rs`는 두 팩과 레거시 저장의 공존, 손상된 수동 슬롯 보호와 순차 저장 뒤 복원을 검증한다.


`cargo test -p story-assets`로 해시 중복 제거, 링크 차단, 변조 감지와 무삽입 조건을 확인한다. `apps/story-nsh/tests/library.rs`는 헤드리스 파일 선택, 중복 카드 거부, 시작 인사 선택, 기록 조회, 이미지 추가와 설명·태그 저장을 검증한다. `reading_modes.rs`는 같은 저장의 독서·채팅·비주얼 노벨 전환과 이전 장면 열기를 확인한다. `diagnostics.rs`는 사용자가 요청한 뒤에만 본문 없는 GET으로 모델 목록을 조회하는지 확인한다. `retry.rs`는 연결할 수 없는 루프백 주소에서 재시도 대기 중 취소와 1회 후 수동 전환을 검사한다.

Linux에서 `cargo test -p story-runtime`으로 내장 Director → Writer, 청크 순서, 취소 뒤 도착한 결과, Mock 번역 성공·실패·취소를 확인했다. `cargo test -p story-nsh`는 NSH 헤드리스에서 내장 두 단계 설정, 플레이, 슬롯 저장·로드, 자동 복원과 서버 설정 변경을 확인한다. `session_lifetime.rs`는 로컬 모의 HTTP 서버를 사용해 번역 중 뒤로가기 후 미저장, 창 크기 변경 후 완료 및 영어 원문 확정 안내를 검사한다. 생성 태스크는 페이지가 아닌 루트 Store 소유자에서 실행하고 세션 종료 시 취소한다. `translation_contract.rs`는 2칸 채널에 65개 SSE 조각을 보내 순서와 본문 보존을 검사한다. 실모델에는 요청하지 않는다. `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `./scripts/check-core-deps.sh`, `./scripts/check-public-config.sh`가 로컬 검증 기준이다. 실기 렌더링, 실모델 한국어 품질, 장시간 동작, RAM/VRAM 및 성능은 [릴리스 게이트](RELEASE-RUNTIME-GATE.md)와 별도로 미검증 상태다.
