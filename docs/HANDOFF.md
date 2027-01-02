# 인수인계 — starfish-rs (2026-12-23 기준)

이 문서는 이 저장소 작업을 이어받는 에이전트를 위한 것입니다. 맨 위부터 읽으면
"지금 어디까지 했고, 다음에 무엇을 어떻게 하며, 무엇을 지켜야 하는지"를 알 수
있게 정리했습니다. 최근 완료된 에픽의 계획과 통합 기록은 `docs/ROADMAP-epic108.md`(WPT 기준선은 `docs/WPT.md`)에
있습니다.

## 0. 현재 상태 요약

- 저장소: `git@github.com:bwikbs/starfish-rs.git`, 브랜치 `main` (`origin/main`과 같음).
- 마지막 기능 PR: Epic 237. 그 뒤는 `git log --first-parent`와 열린 PR(`gh pr list`)을 봅니다.
- **Epic 1–237 완료.** (Epic 97–106 계획: 추적 이슈 #2. 순서는 `docs/WPT.md` "Order of the next epics") 최근 작업:
  - Epic 87: 테두리 변별, 시스템 글꼴 대체, UA 기본 스타일
  - Epic 88: 한중일 줄바꿈, 인라인 배경/테두리 장식, 합성 기울임, 블록 대체 요소
  - Epic 89: shrink-to-fit 고유 폭, flex 블록화·자동 최소 크기, 표 열 폭·세로 정렬, HTML 표현 속성 힌트, 인라인 `vertical-align`
  - Epic 90: 세로 flex의 불확정 크기(sticky footer), 블록-인-인라인 분할, 흐름 밖·퍼센트 크기 대체 요소/폼 컨트롤,
    quirks 모드, 페인트 레이어 영역 한정, 하위 리소스 병렬 prefetch·`<base href>`, `font-size` 키워드,
    SVG 배경 이미지, 요소 효과(transform/opacity/clip)를 줄·텍스트 상자에 중복 적용하던 버그
  - Epic 91: flex 항목이 사용 폭으로 내용 배치(퍼센트 폭·shrink), 퍼센트 높이 flex 컨테이너, 인라인 요소 안의
    abs/float 자식, `<li><a><div>` 마커, viewBox 없는 SVG 이미지 크기 조절, 대체 요소 `z-index`,
    규칙 인덱스로 선택자 매칭(Wikipedia 800→381 ms/프레임), `compatMode`·doctype id·문서 모드 따르는 `innerHTML`·
    스크립트 쪽 `<base href>`
  - Epic 92: 블록의 퍼센트 `height`/`min-height`/`max-height`(`LayoutBox::cb_height`), 대체 요소의 border/padding/
    background·`border-radius:50%`, 스타일이 같으면 프레임 재사용(`Page::render_changed`), 마스크 레이어 영역 한정
    (Wikipedia 376→118 ms), `Content-Type`으로 SVG 판별, URL IDL 속성, `background` 단축 속성의 위치/크기/반복
  - Epic 93: grid 영역·표 셀·`position:relative` `top/bottom`의 퍼센트 높이, 조상 특징 메모로 cascade 절감
    (Wikipedia 121→80 ms, hover 98→59 ms), 인라인 안 float를 그 줄에 배치, `<li><div>` 마커, 블록으로의 장식 전파,
    blend 레이어·그림자 마스크 영역 한정, `background-repeat: space|round`, 스크립트가 넣은 `<base>`, 줄 상자가 요소
    배경·그림자를 줄마다 다시 그리던 버그
  - Epic 94: 단어 사이 공백을 잇는 밑줄과 장식 상자의 색으로 그리는 전파 장식, 바깥 그림자를 border box 밖으로 한정,
    세로 flex·`position:fixed`·표 높이 분배·grid 자기 높이, 글리프/글꼴/shape 캐시, 전환 시작 스타일 보관과 `:has()` 메모
    (Wikipedia 81→50 ms, hover 61→41 ms)
  - Epic 95: 상호작용 상태 변화 시 증분 재스타일(`restyle_interaction`, Wikipedia hover 40→0.7 ms), inset·여러 `box-shadow`,
    중첩 flex 확정 높이·초기 포함 블록·grid `normal`, 물결/점선 무늬 연속·장식 상자별 선·상자 안 끝 공백, 스크립트가 넣은
    `<script>` 실행, `</head>` 뒤 `<script>` 내용 유실 버그
  - Epic 96: jQuery 3.7.1 로드(`document.implementation`, 잘못된 셀렉터의 `SyntaxError`, XHR 콜백, Annex B), 창 셸의 뷰포트
    band 래스터(Wikipedia 래스터 −85 %), 계산 스타일 공유(`Rc<ComputedStyle>`, Wikipedia 4064요소→993할당), 타원 모서리·
    `a / b`·`text-shadow` 목록·각진 spread 그림자, 레이아웃의 스타일 복제 제거(Wikipedia 렌더 65–72→48–52 ms, 부하 30–40)
  - Epic 97: WPT 실행기(`starfish wpt run|report`, testharness·reftest·crashtest, `--port-offset`), C++ 목록 315개
    (`tests/wpt/lists/`), 기준선(`docs/WPT.md`, `tests/wpt/baseline/`: 전체 42.4 %, testharness 14.0 %, reftest 45.7 %),
    GitHub CI(`ci.yml`)·WPT 야간(`wpt-nightly.yml`), 골든 `tests/golden/demo.png`, `docs/PARITY.md`(C++ Spec.md 대비 199행)
  - Epic 107: 엔진 panic 13건 0건으로, flex `order`, XML/XHTML 파서(`html/src/xml.rs`), DOM 인터페이스 객체·이벤트 생성자·
    `DOMException`·스펙 이벤트 디스패치, CSS 단위(`pt`/`cm`/`ch`…)·`@import`·속성·미디어 기능, CSS Color 4·CSSOM 직렬화,
    `<br>` 줄바꿈(원래 없었음), `el.style` 값 검증. WPT 전체 48.2 %(E97 42.4 %), panic 0
  - Epic 98: 문서 인코딩 판별(BOM→Content-Type→`<meta charset>`→windows-1252, `encoding_rs`), `TextEncoder`/`TextDecoder`·
    `atob`/`btoa`, Blob/File/FileReader·`blob:` URL, Fetch(`Headers`/`Request`/`Response`/Body, `AbortSignal`)·XHR JS shim·CORS
    단순 검사와 preflight, `<meta name=referrer>`. WPT 전체 49.2 %(`xhr_basic` 20→86, `fetch_basic` 0→22, `cors` 1→9)
  - Epic 102: 외부 작업 소스(`js/src/tasks.rs`, 소스가 살아 있는 동안 타이머를 실제 시간으로), WebSocket(`tungstenite`),
    EventSource, Dedicated Worker(스레드별 Boa, structured clone), CSP·nosniff·쿠키 Secure/SameSite, WPT 모드 테스트 CA 신뢰.
    testharness 33.5 %(`websocket` 0→197, `worker` 0→83, `csp` 29→44). reftest/crashtest 재측정은 건너뜀(메모리)
  - Epic 100: SVG 필터 그래프(`paint/src/svg_filter.rs`, 프리미티브 16종, HTML 박스의 `filter: url()`), SMIL(`paint/src/smil.rs`),
    Web Animations(`element.animate()`, `Animation`, `KeyframeEffect`, `document.timeline`), Canvas 2D(`Path2D`, `getImageData`,
    패턴, `toDataURL`). `2dcontext` 36→589/634. 통합 후 WPT 재측정은 건너뜀(마일스톤별 수치만 `docs/WPT.md`에)
  - Epic 99: `<iframe>`이 실제 문서를 불러와 그림(`paint/src/frames.rs`), 프레임마다 부모 컨텍스트 안의 realm(`js/src/frames.rs`),
    `postMessage`/`MessageChannel`/`BroadcastChannel`(`js/src/dom/message.rs`), 프레임 안 입력·스크롤·내비게이션, `sandbox`.
    `html_postmessage` 0→27/32. 통합 후 WPT 재측정은 건너뜀
  - Epic 101: 문서 선택(`Document::selection`, `getSelection()`, 하이라이트, 드래그·더블·트리플 클릭), 입력 칸 선택 범위와
    클립보드(Ctrl+A/C/X/V, `copy`/`cut`/`paste`, `navigator.clipboard`), `contenteditable`(`dom/src/editing.rs`, `execCommand`),
    `<select>` 팝업(`cli/src/popup.rs`)과 `select.value`, composition 이벤트 경로. `html_textfieldselection` 0→9/11. 통합 후 WPT 재측정은 건너뜀
  - Epic 103: 변이 프레임 증분화 — `restyle_mutation`(바뀐 노드가 닿는 요소만 다시 cascade), 박스 트리 유지와 부분 레이아웃
    (`starfish_layout::relayout`, `INCREMENTAL = true`), paint-only 프레임과 바뀐 행만 래스터(`paint/src/paint_only.rs`).
    Wikipedia 사본 변이 프레임 53 → 6~13 ms. `STARFISH_CHECK_INCREMENTAL=1`이 자체 검증. 통합 후 WPT 재측정은 건너뜀(E104에서 전체 측정)
  - Epic 104: 메모리 예산과 경량 빌드 — `bench --memory`(`MemoryReport`, `Page::memory()`), 글리프를 그릴 때 하나씩 래스터
    (`paint/src/glyph.rs`, fontdue는 dev-dependency), 퇴출하는 캐시(`paint/src/lru.rs`, 이미지 32 MB), 그린 만큼만 메모리를 쓰는
    레이어(`mallopt`), Cargo feature 6개와 최소 빌드. 최대 RSS Wikipedia 280→188 MB, rust-lang.org 210→96, HN 98→50
  - Epic 105: 임베딩과 자동화 — 라이브러리 `starfish`(`crates/engine`, `WebView`), C ABI(`crates/capi`), CDP 서버
    (`crates/cdp`, `starfish serve --cdp`; Puppeteer·Playwright 연결), 살아 있는 뷰포트(스크롤·resize·관찰자), WPT testdriver,
    접근성 트리(`starfish ax-tree`), Boa 0.22
  - Epic 108: 페이지가 기대하는 대로 — 요소·window·document 인터페이스(M1, M2), 스크립트가 보는 스타일(M3), 그려진 대로의
    기하(M4), 입력 잔여(M5), Chrome과 같은 일상 레이아웃(M7: 마진 상쇄, flex·grid·표 알고리즘, 칠하는 순서), 창에 붙는
    fixed·sticky와 축별 overflow(M8), Chrome과 같은 배경·테두리·마스크(M9), 통합(M6). WPT 전체 74.1 %(E105 59.0 %),
    testdriver 24.1 %. 전에 통과하고 지금 실패하는 128개와 그 이유는 `docs/WPT.md`
- Epic 106(이슈 #12, `docs/ROADMAP-epic106.md`): 기본 빌드 밖 기능 — `idb`(IndexedDB, 파일에 저장; WPT 189/223,
  `docs/design/E106-M2.md`), `webcrypto`(`crypto.subtle`, `ring` 위; WPT 41/93·서브테스트 88.6 %, `docs/design/E106-M3.md`).
  CI `features` 잡이 둘을 켜고 테스트. M3에서 Boa 버그(잡힌 throw가 VM 스택을 남김)를 `third_party/boa_engine`으로 고침.
  `intl`(Boa ICU4X `Intl`+`Temporal`, 바이너리 +17.9 MB, 크레이트 +33, `docs/design/E106-M4.md`). **Epic 106 완료.**
  - Epic 109(`docs/ROADMAP-epic109.md`): WPT 실패가 몰린 동작 — 스타일을 따르는 `innerText`(M1), old value·형제가 있는
    MutationObserver 레코드(M2), `calc()`/`min()`/`max()`/`clamp()`의 지정값 직렬화(M3, `css/src/math.rs`),
    `line-break: loose`(M4), 문단 합치기의 첫 줄만 옮기기·`white-space` 유지(M5). 서브테스트: html_basic 2,132→2,720,
    dom_basic 1,276→1,346, css-values 717→878, css-text 588→797, testdriver editing 817→~6,430, 손실 1(반올림).
  - Epic 110(`docs/ROADMAP-epic110.md`): `ProcessingInstruction` 노드(M1), `Range.createContextualFragment`(M2),
    `execCommand` strikeThrough·sub/sup·createLink/unlink·insertHorizontalRule/insertImage(M3), 전송된 `ArrayBuffer` 분리(M4),
    `clip-path` 무효값·`box-shadow` 정규 순서·수학 함수 타입 검사(M5). dom_basic →1,399, dom_parsing 40→74,
    editing_basic 382→451, css-masking 37→73, css-backgrounds 213→242, css-values →900.
  - Epic 111(`docs/ROADMAP-epic111.md`): `<?…>` bogus comment(M1), `document.all`(M2), 반영 속성 쓰기의
    `attributeChangedCallback`(M3), 대체된 애니메이션 제거(`replaceState`, `remove` 이벤트, M4). html_basic 2,128→2,782,
    html_allcollection 1→40, custom-elements 49→64, web-animations_api 1,040→1,076, 손실 없음.
  - Epic 112(`docs/ROADMAP-epic112.md`): 슬롯 수동 할당·flatten·닫힌 트리의 `assignedSlot`(M1), `slotchange`(M2),
    `template.content`가 트리 밖 DocumentFragment(M3), `relatedTarget` 이벤트 경로·`composedPath()`의 닫힌 트리 숨김(M4).
    shadow_dom_basic 102→242, reftest shadow-dom 17→20, 손실 없음.
  - Epic 113(`docs/ROADMAP-epic113.md`): `el.style` 값 문법 검사(`style/src/grammar.rs`): 정렬·box-shadow·gap·url 수식자(M1),
    color-scheme·text-wrap·애니메이션 시간·text-shadow·flex·transform-origin·그라디언트 위치 등과 정규 순서(M2).
    css-align 195→268, css-masking 37→87, css-text 588→812, css-backgrounds 213→265, 새 손실 없음.
  - Epic 114(`docs/ROADMAP-epic114.md`): 폼 컨트롤 상태 — 값·체크 상태·option 선택 상태를 속성과 분리해 요소에 둠
    (`Element::state`, `dom/src/{forms,select,sanitize}.rs`, M1), option 선택 상태와 HTMLOptionsCollection(M2,
    `js/src/dom/options.{rs,js}`), 값 모드·타입별 정제·`form.reset()`·`:indeterminate`(M3), blur 때 `change`·라디오
    그룹 Tab/화살표·`:active`(M4). 폼 서브테스트 934 → 1,084 / 1,260, 받아들인 손실 2(customizable select).
    **규칙:** 현재 상태는 `Document::control_value` / `checkedness` / `selected_options` / `selectedness`로 읽고
    `value`/`checked`/`selected` 속성으로 읽지 말 것(속성은 기본값).
  - Epic 115(`docs/ROADMAP-epic115.md`): `::first-letter`가 앞뒤 구두점까지 잡고 상자(float·배경)가 됨(M1/M2),
    `::first-line`(파싱, 첫 줄 위 요소의 스타일을 `StyledTree::derive_first_lines`가 다시 계산해 `first_line_of`에 둠,
    `layout_inline`이 첫 줄 스타일로 한 번 더 줄바꿈해 첫 줄 항목을 정함, M3), `quotes: auto`가 언어별 따옴표(M4).
    625개 목록 158→595, `css_CSS2` reftest 2,261→2,686, 손실 없음. **규칙:** 첫 줄 텍스트는
    `BoxStyleRef::Generated { side: FirstLine }`이므로 `Node(elem)`만 보는 코드는 첫 줄을 놓친다(M5 선택 수정 참고).
  - Epic 116(`docs/ROADMAP-epic116.md`): 작성자 배경·테두리가 위젯 외관을 끔(`appearance_fallback`, 체크박스·라디오·range는
    유지, 드롭다운 select는 menulist-button) 및 `revert`가 UA 값(M1), `appearance: none`의 progress/meter/select 원시 외관과
    meter 영역(M2), outline `auto`·`textfield`·모든 줄의 `text-overflow`(잘린 조각은 `ellipsis_hidden`)·빠진 키프레임·시스템 색
    (M3), 증분 검사는 밴드 안만 비교(M4). compute-kind reftest 388→531/538, `css_css-ui` 500/500·32/32, 손실 없음.
- 다음 작업: 백로그(`docs/design/E108-M6.md` "Left as they are", `docs/ROADMAP-epic114.md` "Left",
  `docs/ROADMAP-epic108.md` M5의 미룬 항목). WPT 전체 재측정(2026-12-18): 74.1 %(testdriver 제외; testdriver 24.1 %),
  `tests/wpt/baseline/`이 전 목록의 기준선. 밀린 것: 실제 창에서 E101 수동 확인.
  C++ 참고 저장소(`bfb7295`)와 고정 커밋 WPT는 `~/workspace/work_lwe/work1/starfish`(`third_party/wpt`)에 있습니다(읽기 전용).

## 1. 프로젝트와 빌드

Rust로 새로 만든 브라우저 엔진입니다. 파이프라인은
HTML/CSS 파싱 → 스타일 → 레이아웃 → tiny-skia 페인트 → PNG/창이고, JS는 Boa입니다.

| Crate | 역할 |
|-------|------|
| `dom`, `html`, `css` | DOM, HTML 파서, CSS 파서 |
| `style` | cascade·계산값 (`computed.rs`, `properties.rs`, `cascade.rs`, `ua.rs`, `hints.rs`) |
| `layout` | 박스 트리(`boxtree.rs`), 블록(`block.rs`), 인라인(`inline.rs`), flex/grid/table, `intrinsic.rs` |
| `paint` | 디스플레이 리스트(`display.rs`), 래스터(`raster.rs`), 글꼴(`font.rs`) |
| `net` | file/data/http(s) 로더 (ureq 3 + rustls, 쿠키) |
| `js` | Boa 기반 DOM 바인딩. `third_party/boa_ast`(화살표 함수의 `this`), `third_party/boa_parser`(`let a = 1` 다음 줄이 `, b = 2`로 시작하는 선언), `third_party/boa_engine`(잡힌 throw가 VM 스택을 남기던 것)은 고친 사본(각 README) |
| `engine` | 라이브러리 `starfish`: 창 없는 탭(`webview.rs`), 셸 상태 기계(`shell.rs`), 접근성 트리(`a11y.rs`) |
| `capi` | C ABI(`include/starfish.h`, 손으로 씀; `tests/embed.c`가 확인) |
| `cdp` | CDP 서버 |
| `cli` | `starfish` 바이너리: 창, 명령행, `bench`, WPT 실행기 |

툴체인은 rustc/cargo 1.95.0입니다.

```sh
cargo test --workspace                       # 전체 테스트 (2,500개 안팎)
cargo build                                  # ⚠ cargo test는 target/debug/starfish를 다시 빌드하지 않는다
./target/debug/starfish render <파일|URL> -o out.png [--width 800]
timeout 5 ./target/debug/starfish open <페이지>; echo $?   # 창 모드 스모크 테스트: 124면 정상
cargo build --release                        # LTO 때문에 4분 안팎. 작업 중에는 아래 두 변수로 1분
# export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16   (`off`는 더 느린 코드가 됩니다)
./target/release/starfish bench <페이지> --frames 20        # load / first render / render / interact (ms)
```

WPT (Epic 97, 자세한 것은 `docs/WPT.md`):

```sh
WPT_DIR=<고정 커밋 WPT 사본> ./target/release/starfish wpt run tests/wpt/lists/testharness/dom_basic.res --jobs 6 [--port-offset 300]
./target/release/starfish wpt report tests/wpt/results --baseline tests/wpt/baseline   # 회귀면 종료 코드 1
```

- 이 PC의 다른 세션(work3 `wpt-measure`)이 C++ 측정용 `wpt serve`로 8000번을 오래 쥐고 있을 수 있습니다. 절대 죽이지 말고
  `--port-offset`(예: 300)을 쓰세요. 이 PC에는 pip가 없어서 `./wpt` 런처 대신 `tools.serve`를 직접 띄웁니다.
- 전체 목록은 약 1시간(`--jobs 6`). `--jobs 12`는 메모리 부족으로 백그라운드 작업이 죽은 적이 있습니다.

### 검증 루틴 (모든 변경)

1. `cargo test --workspace`가 전부 통과 (경고 0).
2. **골든 PNG 바이트 동일성.** 변경 **전** HEAD에서
   `cargo build && ./target/debug/starfish render docs/examples/demo.html -o /tmp/demo-base.png`로
   기준을 만들어 둡니다. 변경 후 다시 렌더해 `cmp`합니다.
   - ⚠ 저장소의 `docs/examples/demo.png`는 Epic 1 시절 파일이라 기준이 아닙니다.
3. 관련 예제 렌더를 눈으로 확인합니다(이미지는 Read 도구로 볼 수 있음).
4. 창 모드 스모크 테스트(종료 코드 124).
5. 성능: 릴리스 `bench`로 `docs/BENCH.md`의 수치와 비교해 회귀가 없어야 합니다.

## 2. 반드시 지킬 규칙 (사용자 지시)

- **사용자에게는 한국어로 답합니다.** 코드·식별자·커밋 메시지는 영어입니다.
- **커밋 메시지 끝에는 정확히 아래 두 줄만 둡니다.** `Claude-Session:` 줄은 넣지 않습니다.
  ```
  Co-Authored-By: Claude Code <noreply@anthropic.com>
  Signed-off-by: MuHong Byun <mh.byun@samsung.com>
  ```
- **`main`에 직접 푸쉬하지 않습니다(2026-12-22부터).** 에픽이나 독립된 수정마다 브랜치에서 구현하고,
  PR을 올리고, 리뷰 결과를 PR에 남기고, CI의 세 작업(`ci`, `minimal`, `features`)이 모두 통과하면
  머지합니다. 머지 커밋에도 위의 두 줄을 넣습니다(`gh pr merge N --merge --body "…"`).
  푸쉬는 이 본체 저장소에만 합니다.
  `minimal`은 로컬에서 `RUSTFLAGS="-D warnings"`로 `cargo build -p starfish-cli --no-default-features`와
  `cargo test --workspace --exclude starfish-cdp --no-default-features`를 둘 다 돌려 확인합니다
  (테스트만으로는 CLI의 안 쓰는 코드가 드러나지 않습니다). 스크립트에서만 쓰는 코드와 테스트는
  `#[cfg(feature = "js")]`.
  서브모듈은 푸쉬하지 않고, 서브모듈 포인터 변경도 커밋하지 않습니다.
- 최소 변경 원칙:
  - Epic 117(`docs/ROADMAP-epic117.md`): SVG 요소 인터페이스와 스크립트의 문서 타임라인(`setCurrentTime` 등, M1), SVG DOM
    타입·`baseVal`(M2), SMIL 표본의 `animVal`·`getComputedStyle`과 Boa의 후속 스크립트 `let`/`const` 가시성 수정(M3),
    애니메이션 요소 메서드·`beginEvent` 등·`getBBox`/`getCTM`/`getTotalLength`·`.svg` XML 문서(M4), SVG DOM 지연 평가
    (`svg_dom.js`)와 Boa 전역 조회 비용 수정(M5). `svg_animations` 1→182/273, `selection` 15→44 등 22개 목록 향상, 손실 없음.
  - Epic 118(`docs/ROADMAP-epic118.md`): 제어 문자를 U+FFFD로 그림(M1), `pre-wrap` 보존 공백 매달림·줄 첫머리 공백·
    `<textarea>`(M2), 표의 공백 U+3000과 `line-break: anywhere`(M3), 인라인 상자별 `word-break: break-all` 규칙(UAX #14
    CL/OP/GL 등)과 `a<span> </span>b` 공백 유실 수정(M4), CJK `line-break` strict/normal/loose 표(M5). `css_css-text`
    reftest 338→459/607, testharness 81→97/122, 손실 없음.
  - Epic 119(`docs/ROADMAP-epic119.md`): `aspect-ratio` — `auto && <ratio>`와 box-sizing, 너비가 채워지는 블록의 높이·
    내용 기반 최소 높이(M1), min/max 전이와 intrinsic 크기(M2), abspos와 auto 마진(M3), flex 아이템(M4), grid 아이템과
    flex 아이템 기여(M5), grid 열 기여(M6). `css_css-sizing` reftest 182→265/288, `css_css-flexbox` 467→479, 손실 없음.
  - Epic 120(`docs/ROADMAP-epic120.md`): 카운터와 생성 콘텐츠 — disc·armenian·georgian·cjk-decimal 등 미리 정의된
    카운터 스타일과 내장 스타일 `extends`(M1), 뒤따르는 형제까지 이어지는 `counter-reset` 범위(M2), 생성 텍스트의
    `white-space`·인라인별 `nowrap`·문자열 사이 quote 키워드·잘못된 `counter()` 무시(M3). `css_CSS2` reftest
    2,686→2,727/2,936, `css_css-counter-styles` 25→33, `css_css-lists` 31→36, 손실 없음.
  - Epic 121(`docs/ROADMAP-epic121.md`): 조건부 규칙과 스타일시트 문법 — 초깃값 선언도 지원으로 보는 `@supports`(M1),
    `@media`·`@supports` 중첩과 `;`로 끝나는 at-rule(M2), component value 단위 오류 복구·잘못된 `!`·ID 선택자·
    문자열 줄 이음·url 이스케이프(M3), `@supports` 판정 캐시(M4). `css_css-conditional` 41→75/75, `css_CSS2`
    2,727→2,741, 손실 없음.
  - Epic 122(`docs/ROADMAP-epic122.md`): 박스 속성 값 — 크기·여백·inset·border(물리·논리)의 문법 검사(M1),
    `el.style` 직렬화(`0px`, 같은 두 값은 하나, 정규 색, border 줄 순서)(M2), 음수 `calc()` 0 클램프와
    `will-change`가 만드는 포함 블록(M3). `css_css-logical` 21→50/51, `css_css-backgrounds` 22→31, `css_css-box`
    21→26, 손실 없음.
  - Epic 123(`docs/ROADMAP-epic123.md`): DOM 컬렉션·순회·노드 연산 — live `getElementsBy*()`(M1, 문서
    `mutation_version`이 바뀔 때만 다시 읽음), 스펙 그대로의 `TreeWalker`와 `NodeFilter` 상수(M2, `html.js`),
    `document.cloneNode()`·`Document.append()` 검사·`insertAdjacent*()` 오류·`normalize()`·
    `textContent = undefined`·doctype 식별자(M3). `dom_basic` 117→143/179, 손실 없음.
  - Epic 124(`docs/ROADMAP-epic124.md`): Web Storage — `Storage` 인터페이스와 이름 속성(Proxy), 5 MiB
    할당량과 `QuotaExceededError`(M1), 같은 출처 프레임 간 저장소 공유·`storage` 이벤트·`initStorageEvent`·
    같은 `src` 재설정 시 iframe 재탐색(M2). `webstorage` 4→34/34, 손실 없음.
  - Epic 125(`docs/ROADMAP-epic125.md`): `-webkit-box`와 줄 자르기 — `display: -webkit-box`·
    `-webkit-box-orient` 해석, `-webkit-line-clamp`는 세로 `-webkit-box`에서만(M1), 자식 블록의 줄까지
    세어 자르고 뒤 내용은 그리지 않음·인라인 박스 뒤/빈 줄의 `…`·out-of-flow 박스 유지(M2).
    `css-overflow` reftest 102→116/137, 손실 없음.
  - Epic 126(`docs/ROADMAP-epic126.md`): CSS 토크나이저 — 이름이 UTF-8 문자 단위(`.tést`가 `.tÃ©st`였음),
    `<link>` 시트 CSSOM 텍스트의 charset 디코딩(M1), 따옴표 없는 `url(`은 url 토큰·bad url은 선언 무효·
    `*{…}` 감싸기는 EOF로 닫음·EOF에서 열린 블록은 닫아 직렬화(M2), 짝 맞는 닫는 괄호만 블록을 닫음(M3).
    `css_CSS2` 2742→2766, 손실 없음.
  - Epic 127(`docs/ROADMAP-epic127.md`): `var()` 치환 — 순환은 그 속성을 무효로 해 fallback, 이름 unescape,
    `--a: ;`, 10만 항목 상한(M1), 함수 인자 안의 `var()`·CSS 전역 키워드(M2), 풀리지 않거나 맞지 않는 값은
    unset·`::before` `content`의 `var()`(M3). `css-variables` reftest 60→82/86. 잃은 11개는 테스트·참조가
    둘 다 빈 화면이라 통과하던 것(`color-mix()`가 8비트 sRGB로 저장됨, `TestRendered` 미발송).
  - Epic 128(`docs/ROADMAP-epic128.md`): 색 공간 — a98-rgb·prophoto-rgb·rec2020의 고유 전달 곡선(sRGB 곡선
    근사였음), `display-p3-linear`, 그릴 때 lab/lch·oklab/oklch 명도 clamp(M1), `color-mix()`의
    `srgb-linear`·`xyz*` 공간(M2). `css-color` reftest 115→133/139, 손실 없음.
  - Epic 129(`docs/ROADMAP-epic129.md`): `render --wpt`에서 `reftest-wait`/`test-wait`로 안정된 페이지에
    WPT 하네스의 `TestRendered`(버블링)를 루트에 보내고 다시 quiescence까지 실행(M1). 이 이벤트를 쓰는
    실패 테스트 8개 모두 통과, 손실 없음.
  - Epic 130(`docs/ROADMAP-epic130.md`): `<body>`의 `marginwidth`/`marginheight`·`leftmargin` 등과
    문서를 담은 `<iframe>`의 `marginwidth`/`marginheight`를 body margin 힌트로(M1). `html` reftest
    384→394/471, 손실 없음.
  - Epic 131(`docs/ROADMAP-epic131.md`): 인라인 상자 안의 표 조각을 익명 `inline-table`로(CSS 2.1 §17.2.1
    규칙 3, M1), 그 기준선은 첫 행(M2). `CSS2` reftest 2766→2781/2936, 손실 없음.
  - Epic 132(`docs/ROADMAP-epic132.md`): flex·grid 컨테이너의 abs 자식 정적 위치를 콘텐츠 박스에서
    정렬(M1), `safe`/`unsafe` 정렬과 넘칠 때 `start`(M2). `css-grid` reftest 163→177/222, `css-flexbox`
    480→487/517. 우연히 통과하던 `grid-lanes` 1건 손실.
  - Epic 133–138(에이전트 6개가 각자 worktree에서 병렬로 작업, 통합과 전체 WPT는 한 번에; 결과표는
    `docs/WPT.md` "Epic 133–138"). 손실 3건(ruby float, `pathlength-004b`, `marker-005`).
    - 133: float 옆 정적 위치, rtl 컨테이닝 블록, 줄·BFC 상자를 전체 높이로 float 옆에 배치, max-content에
      float 합산. `css-position` reftest 83→95/108.
    - 134: `text-transform`(titlecase·언어별), 폼 컨트롤 `text-align`, 장식선·강조점, `<pre>` 직후 개행.
    - 135: 음수 크기·잘못된 `flex` 무효, grid `order`, `min/max-height`의 내용 크기 키워드, 퍼센트 replaced
      내재 폭. `css-sizing` 265→280/288.
    - 136: `:not()` 복합 목록, featureless host·`::slotted()::before`, `@namespace`, `display: contents`.
      `selectors` 65→79/81, `css-shadow` 30→44/48.
    - 137: SVG 속성을 캐스케이드에서(`style/src/svg.rs`), `textPath`·마커·`context-fill`. `svg` 95→150/177.
    - 138: Backdrop Root, `clip-path: url()`/`shape()`와 애니메이션, `box-shadow`, 오버레이 스크롤바라
      `scrollbar-gutter` 무효. `filter-effects` 110→122/131.
  - Epic 140–142, 144(PR #18–#20, #17; 결과표와 손실은 `docs/WPT.md` "Epic 140–142, 144"). 후속 수정 #22, #23.
    - 140: `text-spacing-trim`·`text-autospace`, 하이픈·동남아 줄바꿈, 양쪽 정렬 탭. `css-text` 479→557/607.
    - 141: 세로쓰기 상자 크기, grid·flex 배치, 루비. `css-flexbox` 499→512/517, `css-grid` 189→201/222.
    - 142: 다단을 "한 단으로 길게 배치한 뒤 자르기"로 다시 작성(`layout/src/multicol.rs`), size containment,
      sticky. `css-multicol` 67→78/79, `css-break` 21→33/34.
    - 144: 커스텀 요소 반응·업그레이드, streams, `Attr` 노드, realm 사이 객체 차단. `custom-elements`
      6→20/24, `streams` 0→13/13, `websocket` 198→256/261.
    - #23: 큰 높이·깊은 중첩 다단의 멈춤, Boa `Symbol.for`의 스레드 경쟁(CI에서 가끔 실패하던 원인).
  - Epic 139, 143, 145–158(각 `docs/ROADMAP-epicNN.md`에 구조·수치·남은 것; 전체 WPT는 `docs/WPT.md` "Epic 139–155"):
    - 139(#21): 애니메이션·전환과 그 시계. 143(#16): HTML 요소의 DOM 인터페이스와 폼.
    - 145(#29, #32, #35, #40): 페이지가 네트워크에 요청할 수 있는 것을 한 곳에서 판정, 창은 자기 출처만 읽음.
    - 146(#33, #37): 큰 페이지의 DOM 조작과 부분 레이아웃. 147(#39): ES 모듈·import map·모듈 워커.
    - 148(#27): 3D 변환, SVG 내용의 CSS 변환. 149(#34): 글꼴·그라디언트·색·`OffscreenCanvas`.
    - 150(#36): Boa 속도와 리스너 오류 보고. 151(#38): 실제 사이트에서 본 레이아웃 결함.
    - 152(#42): WOFF/WOFF2·`FontFace`·`br`. #41: 엔진 안의 오류를 페이지가 잡고, 프로세스는 끝나지 않음.
    - 153(#43): 프레임워크 앱(키보드·폼·히스토리). 154(#44): `Intl` 기본 내장(9개 언어)·`popover`·
      `ElementInternals`, 작은 변경의 증분 재스타일(`:has()`·카운터 포함).
    - 155(#45): 섀도 트리·슬롯 안의 증분 재스타일(`style/src/scoped.rs`)과 박스 트리 부분 갱신.
    - 156(#47): 라이브러리 앱 12개를 Chrome과 비교. 포인터 위치(`offsetX`), 히트 테스트(그리는 순서·SVG 도형,
      `paint/src/svg_hit.rs`), 누를 때의 선택·포커스, 보존된 공백의 사각형, 지정값 직렬화(`css/src/tidy.rs`).
    - 157(#48): 라이브러리 앱 24개. XPath(`js/src/dom/xpath.rs`), XML 문서, `Range` 내용의 복제·추출,
      `getTargetRanges()`, 포커스를 잃는 경우, 마우스·포커스 이벤트의 필드(`Page::pointer_moved`, `focus_moved`).
    - 158(#49): 기본 글꼴을 Chrome과 같게(Liberation), 공백·인라인 박스를 넘는 커닝(`TextMeasurer::kern`),
      내용 폭 상자 안의 `%` 여백(`intrinsic::edge_base`). 예제·테스트의 기준 화면은 내장 글꼴로만 그립니다.
    - 159(#50): 폼 컨트롤의 크기와 모양을 Chrome과 같게(`paint/src/native.rs`), 공백이 속한 인라인 박스
      (`PlacedItem::space_from`), 줄 전체에 대한 양방향 정렬(`layout/src/bidi.rs`).
    - 160(#51): 없는 이미지를 Chrome처럼 아이콘과 `alt` 글자로 배치(`boxtree::missing_images`, 받는 중과 없음은
      `ImageSource::missing`으로 구분), SVG 글자를 `paint/src/svg_text.rs`로 다시 씀(글자별 위치 목록, `<tspan>`별 글꼴과 색,
      줄별 `text-anchor`, 외곽선과 그라디언트), CSS로 준 도형 크기의 `getBBox()`, SVG 그룹의 `opacity`
    - 161(#52): 스레드 사이의 `MessagePort`·전송 목록·`BroadcastChannel`(`js/src/dom/port.rs`), 워커의 실제 시계,
      `on…` 처리기의 순서. WPT는 목록 340개를 모두 돌립니다(156–160은 155개를 빠뜨렸음).
    - 162(#53): 요청이 엔진 스레드를 막지 않음(`net/src/flight.rs`, `RouterLoader::spawn`). 스크립트·이미지·프레임·`fetch`·XHR은
      `Ticket`을 받아 두고 `settle`이 도착을 확인합니다. 스레드가 없는 로더(테스트, `data:`, `file:`)는 전처럼 바로 읽습니다.
    - 163(#54): 바뀐 만큼만 스타일 재계산. `@scope`가 있어도 부분 계산, `Reach`는 시트가 같으면 재사용, 조합자 왼쪽 `:has()`의
      답을 `StyledTree::has_answers`에 보관. `:has()`는 기준 요소에서 앞으로 맞춥니다(`matching::has_from`). `&`는 `:is(부모)`입니다.
    - 164(#55): 답이 달라진 것만 재계산. 자식이 물려받는 것이 같으면 자식을 건너뜁니다(`ComputedStyle::passes_on_as`,
      `takes_parent`). 부모에서 새로 읽는 것이 생기면 `passes_on_as`에 더해야 합니다. 전체 계산 뒤에는 `prepare_restyle`이
      큰 요소의 `:has()` 답을 구해 둡니다. `:empty`는 공백도 내용으로 봅니다.
    - 165(#56): WebAssembly(`js/src/wasm/`, 인터프리터 `wasmi`, 사용자 결정 2026-12-24). 모듈이 스크립트를 부르면 멈췄다가
      재개합니다(`call_resumable`). `memory.buffer`는 모듈의 메모리를 그대로 봅니다. 모듈을 돌리는 코드를 새로 더하면 그 뒤에
      반드시 `settle`을 불러야 합니다(`unsafe`의 전제). 예외·GC·스레드는 `wasmi`에 없습니다.
    - 166(#57): 다른 출처의 창을 가리키는 프록시를 같은 출처의 영역들이 나눠 씁니다(`parent.parent === top`). 만든 영역은
      이미 없을 수 있으므로 누가 부르는지는 `entered`로 봅니다. bbc.com이 가끔 끝나지 않던 원인입니다.
    - 167(#58): 프레임의 창은 이동해도 같은 객체입니다(`StandIn`, `frames.rs`의 `seen`). 출처는 쓸 때마다 검사합니다. Rust에서
      스크립트에 창을 줄 때는 `global_object()`가 아니라 `realm().global_this()`나 `window_of`를 씁니다.
    - 168(#59): `error.stack`과 흔한 오류 메시지가 V8과 같은 꼴입니다. 우리 스크립트는 `set_host_sources(true)` 상태에서
      컴파일해야 스택에 나오지 않습니다(`globals::install`, 워커의 `install_scope`가 켭니다).
    - 169(#60): 엔진의 스크립트는 스레드마다 한 번만 컴파일합니다(`ctx.eval_shared`). 새 `.js`도 이것으로 실행하되, 선언이나
      tagged template 없이 식 하나여야 합니다. 페이지 이동 100 → 27 ms, 프레임 하나 97 → 29 ms.
    - 170(#61): 실제 사이트 40곳에서 찾은 문제입니다. 문서는 `ResourceLoader::document`로 요청합니다(HTML `Accept`, 오류 상태의
      본문도 표시). `document.write`는 앞서 쓴 노드를 유지하고 외부 스크립트를 기다립니다. `Date.parse`는 V8과 같습니다(`date/parse.rs`).
    - 171(#62): 무거운 사이트의 속도입니다. 선택자 색인은 가장 드문 클래스로 묶습니다(`rule_index.rs`). CSSOM은 규칙별 조각
      (`starfish_dom::SheetText`)만 갱신하고, 시트 텍스트는 Rust(`sheet_scan.rs`)가 읽습니다. `sheets.js`에 글자 단위 반복문을 두지 마세요.
    - 172(#63): `Intl` 40개 언어. `crates/js/src/intl/*.json`은 직접 고치지 말고 `tools/intl/locales.py`로 만듭니다(설치된 Chrome에 묻습니다).
    - 173(#64): JS 엔진 속도입니다. 셰이프에는 재사용하지 않는 번호(`ShapeId`)가 있고 인라인 캐시는 번호만 적습니다. 속성을 추가하는
      쓰기는 프로토타입 셰이프의 `version`을 확인하는 빠른 길(`InlineCache::add`)로 갑니다. 셰이프를 제자리에서 바꾸는 코드를 새로
      넣으면 `version`도 바꿔야 합니다. 엔진을 고치면 test262로 이전 결과와 비교하세요(`docs/ROADMAP-epic173.md`).
    - 174: 스크립트가 프로세스를 끝내거나 멈추게 하던 곳입니다(test262 29개와 직접 찾은 것). 함수의 `Scope`는 모든 호출이 나눠 쓰므로
      `eval`이 더한 변수는 그 호출의 환경에만 있습니다(`Scope::set_added_by_eval`, `is_deleted_binding`). 문자열을 길게 만드는 코드를
      새로 더하면 `String::check_length`를 거쳐야 합니다.
    - 175: `using`·`await using`이 블록 끝에서 정리합니다. 숨은 try/finally로 컴파일합니다(`bytecompiler/disposal.rs`의
      `push_disposal`/`pop_disposal`). 정리 단계는 `builtins/disposable.rs`의 `DisposeCapability::dispose` 하나이고
      `DisposableStack`·`AsyncDisposableStack`도 이것을 씁니다. 파서에서 같은 줄의 다음 토큰을 볼 때는 `Cursor::peek_on_line`을
      씁니다. `peek_no_skip_line_term`은 문장 앞의 줄바꿈도 한 칸으로 셉니다. Boa의 `experimental`은 켜지 않습니다(Chrome에 없는
      `Promise.allKeyed`가 따라옵니다). Chrome에 있는 것은 하나씩 꺼냅니다.
      WPT 목록은 세 갈래로 함께 돌리지 마세요(동시 18개). 2026-12-28에 이 PC의 메모리가 바닥나 데스크톱 세션이 끝났습니다.
    - 176: `Uint8Array`의 base64·hex(`typed_array/base64.rs`), `Iterator.zip`·`zipKeyed`(`iterator_helper/zip.rs`),
      `Iterator.prototype.join`입니다. 이터레이터 여럿을 닫는 일은 `close_all` 하나가 뒤에서 앞으로 합니다.
      WPT 보고서에서 한 목록의 결과가 통째로 `error`이면(5 ms 안팎) 그 목록을 이전 바이너리와 함께 다시 돌려 보세요.
      페이지를 읽기 전에 실패한 것입니다(#66의 `xhr_basic`, 원인은 모릅니다).
    - 177: 터치·펜·오른쪽/가운데 버튼입니다. 손가락은 `engine/src/touch.rs`가 맡고, 탭은 `Shell::frame`이 마우스 프레임 두 번
      (누름, 뗌)으로 돌립니다. 이때 포인터 이벤트는 이미 나갔으므로 `Fires::Mouse`입니다. 포인터 캡처는 다음 포인터 이벤트에서
      시작하고 끝납니다(`dom/view.rs`의 `settle`). `lostpointercapture` → 경계 이벤트 → `gotpointercapture` 순서를 지키려고
      `Shell`이 먼저 `captor`를 묻고, `gotpointercapture`는 이벤트를 보낼 때 나갑니다. `ontouchstart`와 `maxTouchPoints`는
      `WebView::set_touch_screen` 뒤에 읽은 문서에만 있습니다(페이지가 터치 화면을 이것으로 알아봅니다).
    - 178: 슬라이더를 마우스·손가락·키로 움직입니다(`Page::slide`, `slide_by_key`). 숫자 칸의 위/아래 키는 `html.js`가 이미
      합니다. 이미지 맵의 `<area>`는 `Document::area_at` 하나로 셸의 적중 판정과 `elementFromPoint`가 함께 찾습니다. `<area>`에는
      상자가 없어 링크 주소는 `PageInfo::links`가 아니라 `Page::area_link`가 줍니다.
    - 179: 끌어다 놓기. 상태는 셸(`engine/src/drag.rs`)이, 데이터는 `ScriptSession::drag`가 가집니다. 이벤트마다
      `clipboard.js`의 `open`이 그 realm의 `DataTransfer`를 새로 만들고 `close`가 비웁니다. realm 사이는 구조화 복제로만
      넘깁니다(다른 출처 프레임에 객체가 새지 않게). 끌기 시작 거리는 Chrome처럼 링크 40px, 이미지 5px, 나머지 3px입니다.
    - 180: 뒤로·앞으로·새로 고침이 보던 자리로 돌아갑니다(`Shell::restore`, 항목마다 `Entry::scroll`). 페이지가 아직 짧으면
      3초까지 길어지기를 기다리고, 그 사이 누가 스크롤하면 그만둡니다. `scrollRestoration = 'manual'`을 따르고,
      `pushState('#x')`는 이제 스크롤하지 않습니다(`HostRequest::PushState::jump`).
    - 181: 선택한 글을 끌어 입력란·편집 영역에 놓습니다(`Page::drag_source`가 선택 위의 누름을 알아보고, `Page::drop_text`가
      렌더 뒤·`dragend` 앞에 넣음). 고칠 수 있는 곳에서 끌면 옮기고(`deleteByDrag`), 아니면 복사합니다. 선택 위를 누르면
      끌지 않고 뗄 때에야 선택이 풀립니다.
    - 182: `getComputedStyle`은 요소가 있는 페이지의 스타일을 답합니다(`computed.rs`의 `page_of`: 프레임이면 그 realm).
      어느 페이지에도 없는 요소는 Chrome처럼 빈 문자열과 길이 0입니다.
    - 183: 손가락을 튕기면 스크롤이 이어집니다(`touch.rs`의 `Fling`: 마지막 0.1초의 빠르기, 0.325초마다 1/e). 새 손가락·휠·키·
      마우스·스크립트의 스크롤이 멈추고, 멈춘 손가락은 탭이 아닙니다. 임베더가 `advance`로 시간을 줘야 움직입니다.
    - 184: CDP가 HTTP 요청을 모두 알리고(`Network`), 클라이언트가 멈추고 바꿀 수 있습니다(`Fetch`). `net/src/watch.rs`의 `Watch`를
      `RouterLoader::watched`로 답니다. 멈춘 요청은 부르는 스레드(엔진일 수 있음)를 세우므로 그 답은 소켓 스레드가 처리합니다
      (`cdp/src/traffic.rs`). 요청의 종류는 스레드마다의 값(`load_as`)으로 전합니다.
    - 185: 두 손가락으로 화면을 4배까지 확대합니다(`engine/src/zoom.rs`의 `Zoom`, `visualViewport`). 레이아웃과 `Shell::buf`는
      확대 전 그대로이고, 보여 줄 때만 픽셀을 키웁니다. `Contact`의 좌표는 화면 기준이라 페이지에 줄 때 `Zoom::point`로 바꿉니다.
    - 186: CDP로 쿠키를 읽고 쓰고 지우며(`cdp/src/cookies.rs`, `net/src/jar.rs`), 세션마다 헤더와 User-Agent를 정합니다
      (`Listener::own`, `navigator`는 `Setup`). 요청의 기본 `User-Agent`(`starfish-rs/…`)와 `navigator.userAgent`는 서로 다른 값입니다.
    - 187: 느린 두 곳. 색이 다른 테두리는 한 면에 속한 구간을 한 번에 칠합니다(`paint/src/border.rs`). `render`는 워커들이 모두
      쉬면(`dom/port.rs`의 `Busy`가 0) 4초를 기다리지 않습니다. 워커로 가는 메시지는 꼭 `Bell`로 보냅니다(그래야 세어집니다).
    - 188: 편집에서 문단과 문단에 싸이지 않은 줄을 합치기(`dom/src/editing.rs`의 `delete_joining`). 합치는 것은 늘 끝점의
      한 줄이고(`line_end`), 블록 앞의 빈 줄은 그 줄만 지웁니다(`at_line_start`). WPT `testdriver/editing` 253 → 375 / 463.
    - 189: 편집 중 친 공백이 보입니다(`dom/src/editing.rs`). 편집 전 보이던 공백 수를 세고(`blanks`) 편집 뒤 `&nbsp;`를 섞어
      다시 씁니다(`put_text`). 빈 줄에는 `<br>`를 둡니다(`open_line`). `white-space`는 부르는 쪽이 `white_space_of`의 노드로
      찾아 넘깁니다. 줄바꿈이 보존되는 곳의 Shift+Enter는 `\n`, 서식 안의 Enter는 서식을 잇습니다. `innerHTML`은 `&nbsp;`를 씁니다.
    - 190: `pointerrawupdate`(`js/src/lib.rs`의 `RAW`, 듣는 곳이 있을 때만), `getCoalescedEvents`, 프레임의 `isSecureContext`.
      https testdriver 시험이 돕니다. `performance.now()`로 기다리는 루프가 끝나도록 10,000번 읽으면 시계가 1 ms씩 갑니다(`timer.rs`의 `read`).
    - 191: 붙여넣기·잘라내기의 `beforeinput`/`input`(`paint/src/textsel.rs`의 `paste`, `cut`)과 입력란 타이핑의 `beforeinput`(`shell.rs`).
      복사는 `text/html`도 남깁니다(`Document::selected_html`, `Clipboard::set_html`, 프로세스 안에서만). 복사한 글과 `innerText`는
      `layout/src/rendered.rs`를 함께 씁니다.
    - 192: 편집 영역에 서식을 살려 붙여넣기(`dom/src/editing.rs`의 `insert_nodes`)와 `insertHTML` 명령. 붙여넣는 HTML은
      `paint/src/pasted.rs`의 허용 목록만 통과합니다. 새 요소·속성을 허용할 때는 스크립트를 실행하거나 파일을 읽지 않는지 확인하세요.
    - 193: Ctrl+Backspace/Delete와 Ctrl+←/→는 단어 단위(`dom/src/editing.rs`의 `step_word`, 입력란은 `paint/src/lib.rs`의 `word_end`).
      숫자 입력란의 화살표 키도 `beforeinput`을 먼저 보냅니다(`html.js`).
    - 194: 섀도 DOM 안의 초점. Tab 순서는 `paint/src/lib.rs`의 `tab_order`(섀도 트리와 슬롯마다 따로 `tabindex` 정렬),
      클릭 초점은 `focusable_ancestor`(보이는 트리 기준)와 `focus_delegate`. `delegatesFocus`는 `Document`가 기억합니다.
      WPT 실행기는 testdriver의 `timeout=long` 시험에 60초를 줍니다(전에는 모두 10초).
    - 195: 사용자 조작 상태(`navigator.userActivation`)와 `showPicker()`. 상태는 `js/src/frames.rs`의 `activate`/`activation`이
      문서마다 갖고, `<select>`는 `HostRequest::Picker`로 셸의 목록을 엽니다. `<input>`의 선택기와 전체 화면은 아직 없습니다.
    - 196: 폼 입력 검증. `style/src/validity.rs` 하나가 `el.validity`와 `:invalid`를 함께 정합니다(`pattern`은 `regress`로 검사).
      화면의 글자는 `Document::control_value`, 스크립트와 전송이 읽는 값은 `Document::api_value`입니다.
      시험 목록 `testdriver/html_constraints.res`를 추가했습니다.
    - 197: 페이지 가로 스크롤. 그림과 `PageInfo`의 상자가 `Shell::left`만큼 왼쪽으로 옮겨져 있습니다(가로는 창 좌표,
      세로는 페이지 좌표). 페이지 좌표가 필요하면 `Page::on_page`를 씁니다.
      휠은 포인터 아래 요소가 들어 있는 스크롤 상자만 움직입니다(`Page::within`).
    - 198: DOM·XHR·fetch에 남은 표준 차이. 문서는 서버가 알려 준 MIME 종류대로 읽습니다(`starfish_net::document_type`,
      `starfish_html::parse_as`): XML이면 XML 파서, `text/plain`이나 스크립트, CSS, JSON이면 글자 그대로. XML 문서의
      `innerHTML`과 `XMLSerializer`는 `crates/js/src/dom/xml.rs`가 맡습니다. 스크립트가 만든 문서에 속한 노드는
      `DomState::owners`로 압니다. 목록에서 `auto-fail`로 꺼 두었던 시험 중 통과하는 것을 다시 켰습니다.
    - 199: C++ 엔진 결과대로 `auto-fail`로 꺼져 있던 시험 22,000여 개를 모두 다시 재어, 통과하는 10,043개를 목록에 켰습니다.
      코드 변경은 없습니다. 통과율의 분모가 커졌으므로 이전 에픽의 수치와 바로 비교하지 않습니다.
    - 200: `getComputedStyle`이 선언된 값을 돌려줍니다. 엔진이 쓰지 않는 속성과 `url()`이 아닌 이미지는
      `crates/style/src/kept.rs`의 표(`PROPS`)에 따라 계산값 글자로 보관하고, 엔진이 쓰는 속성은 `serialize.rs`가 씁니다.
      지원하지 않는 기능을 있다고 알리는 값은 표에 넣지 않습니다(예: `resize`). 표에 있어도 `@supports` 답은 그대로입니다.
    - 201: 그리드가 실제 트랙을 알려 줍니다. `layout_grid`가 배치한 트랙을 `LayoutBox::grid_tracks`(`AxisTracks`)에 남기고
      `getComputedStyle`이 그것을 씁니다(상자가 없으면 계산값). 접힌 `auto-fit` 트랙, 첫 줄 앞의 트랙, `min/max-height`에 따른
      반복 개수도 맞췄습니다. 줄 번호를 가진 절대 배치 상자는 항목 안에 있어도 그리드의 영역에 놓입니다(`areas_below`).
      `GridPlacement::Named`의 `nth` 0은 "번호를 주지 않음"입니다(`a`와 `1 a`는 뜻이 다릅니다).
    - 202: 그리드 정렬. 같은 행의 항목이 기준선을 맞추고(`by_baseline`, 행 높이도 그만큼), 세로쓰기 그리드는
      `layout_vertical_grid`가 열을 아래로 놓습니다(`runs_down`, 하위 그리드와 grid lanes는 전처럼 가로). `self-start`/`self-end`/`left`/`right`는
      `own_side`가 물리 축에서 풉니다(그리드·flex·정적 위치 공통). 남은 것은 `docs/ROADMAP-epic202.md`.
    - 203: 그리드·flex 밖의 정렬. 절대 배치 상자는 두 inset 사이에서 `align-self`/`justify-self`를 따르고(`Align::place`),
      블록은 `justify-self`(`Align::in_flow`)와 `align-content`(`content_shift`)를 따릅니다. 축의 방향은 `Axes`가 갖습니다.
      단에 잘리는 상자는 옮기지 않습니다(`LayoutCache::column_height`). 남은 것은 `docs/ROADMAP-epic203.md`.
    - 204: 스크립트가 보는 컨테이너 쿼리. 조건은 `crates/css/src/container.rs`가 읽고, 컨테이너는 `Around`가 만드는 중인
      트리에서 조상을 따라 찾습니다. 크기는 `StyledTree::sizes`에 있고 `asks_for`가 다르다고 하면 다시 스타일합니다
      (`Page::render`, `DomState::restyle`). 남은 것은 `docs/ROADMAP-epic204.md`.
    - 205: `@scope`와 캐스케이드 순서. 규칙(`Rule`)이 자기 범위(`scope`)와 컨테이너 조건(`queries`)을 들고 시트의 제자리에
      있습니다. 범위의 시작은 `matching.rs`의 `in_scope`가 바깥 범위부터 한 번씩 찾습니다. `revert` 세 가지는
      `cascade.rs`의 `Before`가 출처·레이어·규칙이 시작될 때의 값을 기억했다가 되돌립니다(`docs/ROADMAP-epic205.md`).
    - 206: flexbox의 방향·기준선·너비. `start`·`left` 등은 `FlexStart`와 다른 값이고, `flex.rs`의 `from_start`와
      `cross_side`가 뒤집힌 축에 맞춰 바꿉니다. 기준선은 `inline.rs`의 `item_baseline`이 두 축에서 찾습니다(1 = 위에서,
      0 = 왼쪽에서). `visibility: collapse`가 바뀌면 상자를 다시 만듭니다. 남은 것은 `docs/ROADMAP-epic206.md`.
    - 207: CSSOM View. 스크롤 위치는 음수일 수 있고(rtl, `vertical-rl`, 뒤집힌 flex) 범위는 `LayoutBox::scroll_range`가
      냅니다. `set_scroll_offset`은 자르지 않으므로 읽는 쪽이 범위로 자릅니다. 부드러운 스크롤과 `scrollIntoView`는
      `view.js`의 `glide`와 `reveal`, 빈 인라인 요소와 `<br>`의 자리는 `rects.rs`의 `nothing`입니다. 표의 열은 rtl에서
      오른쪽부터 셉니다(`place_cells`). 남은 것은 `docs/ROADMAP-epic207.md`.
    - 208: 세로쓰기. 블록·줄·float·표·다단·그리드·절대 위치 코드는 가로줄만 압니다. 세로줄 상자는 `layout/src/turn.rs`의
      `Frame` 안에서, 물리 속성을 돌린 스타일 트리(`cache.turned`)로 배치한 뒤 상자를 되돌립니다. 그 안에서 같은 방향은
      `WritingMode::Turned`, 따로 배치되는 나란한 상자는 `Parallel`, 직교 상자는 `VerticalLr`/`VerticalRl`로 보입니다.
      flex 컨테이너와 대체 요소는 늘 페이지 그대로 배치합니다. 배치 코드에서 `left`·`right`처럼 페이지 기준 값이
      필요하면 `turn::on_page`를 거칩니다. 남은 것은 `docs/ROADMAP-epic208.md`.
    - 209: 표와 위치 지정. `table.rs`는 셀이 시작하지 않는 열을 세지 않고(`place_cells`), 높이는 줄 그룹(`Section`) 단위로 나눈
      뒤 그 안의 줄에 나눕니다. 셀 안의 스크롤 상자는 표나 셀에 `height`가 있을 때만 0으로 재므로 측정 캐시의 종류가 둘입니다
      (`TableCellHeight`, `TableCellHeightKnown`). 줄과 줄 그룹의 배경은 셀 안에만 칠하고, 열의 상자는 `LayoutBox::columns`에
      있습니다. 테두리의 초기 두께는 3px(`medium`)이고 `finish_borders`가 스타일이 없으면 0으로 만듭니다.
      남은 것은 `docs/ROADMAP-epic209.md`.
    - 210: 파싱 중에 도는 스크립트. 파서는 여전히 트리를 한 번에 만들지만, 도는 스크립트 뒤의 노드를 트리에서 떼어
      `WriteState::ahead`(`js/src/dom/write.rs`)에 두고 다음 스크립트 전까지만 되돌려 붙입니다(`stop_at`, `parse_rest`).
      그래서 `<head>`의 스크립트에서 `document.body`는 `null`이고, 커스텀 요소와 `MutationObserver`는 노드가 붙는 대로
      반응합니다. 파서가 붙이는 노드는 `observer::record_childlist`가 아니라 `observer::parsed`를 지납니다(이미지·링크를 두 번
      읽지 않도록). 테스트에서 `document.body`를 쓰는 스크립트는 `<body>` 안에 둡니다. 스크립트 종류(`type`, `language`,
      `for`/`event`)는 `collect::kind`. 남은 것은 `docs/ROADMAP-epic210.md`.
    - 211: 글줄. 줄이 끊길 수 있는 곳은 `break_opportunities`(항목 사이)와 `word_pieces`(낱말 안)가 정하고, `overflow-wrap`은
      다른 곳에서 못 끊을 때만 씁니다(`loose`, `chain_w`: 떨어질 수 없는 항목 전체의 폭). `break-spaces`의 공백은 하나하나가
      낱말(`" "`)이고, 줄 끝에 걸리는 공백(`hangs`)은 정렬과 상자 크기에서 빠집니다(`hang`, `lead`). 셀을 꽉 채우는 네모
      글리프는 픽셀 줄에 맞춥니다(`glyph.rs`의 `bar`). 남은 것은 `docs/ROADMAP-epic211.md`.
    - 212: 도형. `shape-outside`의 윤곽은 `layout/src/shape.rs`의 `Outline`(픽셀 줄마다 좌우 끝)이고, 줄은 `line_offsets`로
      윤곽을 따라가지만 블록과 다른 플로트는 여백 상자를 따릅니다. 이미지의 불투명한 픽셀은 `ImageSource::filled_rows`가 줍니다.
      SVG 요소의 `clip-path`와 `<clipPath>` 내용은 `paint/src/svg_clip.rs`(`Clipper`)가 만듭니다. 도형뿐이면 `PushSvgClip`,
      글자나 겹친 클립이 있으면 흰색으로 그린 `PushSvgMask`입니다. 남은 것은 `docs/ROADMAP-epic212.md`.
    - 213: grid lanes(`display: grid-lanes`, 예전 masonry를 대체). 스타일에서는 `display`가 grid 그대로이고 `grid_lanes`만 켜집니다.
      트랙 크기는 일반 grid 코드가 정합니다: 자동 배치 항목은 `place_lanes`가 시작할 수 있는 줄마다 복사본(`PlacedItem`)을 하나씩 두고,
      `size_tracks`가 같은 트랙의 항목을 하나로 묶습니다. 실제 자리는 `fill_lanes`와 `grid/lanes.rs`의 `Lanes`가 하나씩 배치하며 정합니다.
      자동 배치되는 subgrid 안의 항목은 `Anywhere`가 가능한 모든 트랙에 놓습니다. 폭 계산(`intrinsic.rs`의 `column_needs`)도 같은 규칙을
      따로 구현하므로 한쪽을 고치면 다른 쪽도 봐야 합니다.
    - 214: 간격 장식(`row-rule`, `column-rule`과 `rule-*`)과 `column-height`/`column-wrap`. 속성은 모두 `style/src/gap_rules.rs`에 있고
      `properties.rs`, `serialize.rs`, `shorthands.rs`, `animate.rs`는 `gap_rules::is(name)`으로 넘기기만 합니다. 레이아웃은 간격을 교차점에서
      자른 `Gap`(조각과 `Joint`)으로 알려 주고, `layout/src/gaps.rs`가 `*-break`, `*-inset-*`에 따라 잇고 줄여 `LayoutBox::gap_lines`를
      만듭니다. 감기는 단의 행은 `multicol.rs`의 `OwnRows`입니다. 남은 것은 `docs/ROADMAP-epic214.md`.
    - 215: CSS 이미지. `object-fit`/`object-position`/`object-view-box`는 이미지, SVG, 포스터, 캔버스 모두 `paint/src/display.rs`의 `fitted`
      한 곳에서 계산합니다. 이미지 함수의 문법 검사와 직렬화는 `style/src/images.rs`(지정값 `specified`, 계산값 `computed`)에 있고, 그리는 값은
      `properties.rs`의 `bg_image_from_function`이 만듭니다. `image-set()`에서 고른 해상도는 URL 끝의 `starfish_style::DENSITY`로 전달되므로
      자연 크기는 `ImageSource::natural_size`로 읽어야 합니다. `contain-intrinsic-size`는 `ComputedStyle::size_contained()`에 들어 있습니다.
      두 번째 캐스케이드 단계는 `all`이 없으면 `color`를 다시 적용하지 않습니다. 남은 것은 `docs/ROADMAP-epic215.md`.
    - 216: 글자의 선과 표시. 강조점은 반 크기의 글리프(`paint/src/display.rs`의 `emit_emphasis_marks`)이고, 그 자리는 줄 높이에 들어갑니다.
      루비 주석은 `layout/src/ruby.rs`의 `annotate`가 본문 글자에 붙여 놓고 강조점을 그 바깥에 둡니다. 루비 상자의 본문은
      `LayoutBox::ruby_base`가 가리키는 자식입니다. 장식 속성의 값은 `style/src/text_lines.rs`에 있고 `text-decoration-inset`은
      `layout/src/deco.rs`가 블록마다 따로 계산해 `deco_ends`에 넣습니다. `text-decoration-skip-spaces`의 초기값은 명세(`start end`)와
      달리 `none`입니다. 남은 것은 `docs/ROADMAP-epic216.md`.
    - 217: 루비. 계산된 `display`는 `Inline`이나 `Block`이고 어느 부분인지는 `ComputedStyle::ruby`(`RubyPart`)가 말합니다. 상자는
      `layout/src/ruby.rs`의 `children`이 만듭니다. 본문 하나마다 주석과 함께 한 열(`ruby_base`가 있는 인라인 블록)이 되고, 줄바꿈은
      `inline.rs`의 `break_opportunities`가 그 열을 본문 글자로 봅니다. `ruby-align`은 `align`/`spread`가 맞추고, 그때 남은 자리
      (`ruby_free`)만큼 `overhang`이 열의 여백을 줄여 주석을 옆 글자 위로 보냅니다. 폭을 잴 때 쓰는 사본(`LayoutBox::fresh`)에도
      `ruby_base`가 있어야 합니다. 남은 것은 `docs/ROADMAP-epic217.md`.
    - 218: `line-clamp`. 값은 `style/src/clamp.rs`(`max-lines`·`block-ellipsis`·`continue`, 단축 속성 둘), 쓰는 쪽은
      `ComputedStyle::clamps()`. 배치는 `layout/src/clamp.rs`의 `lay`가 전체를 한 번 배치해 자를 자리(`find`)를 찾고, 그 뒤를 뺀 채
      다시 배치합니다. 뺀 상자는 `seen_to`가 음의 무한대인 채 뒤에 붙습니다(안 보이고 스크롤 범위에도 없음). 줄임표는
      `layout_inline`의 `cut`이 마지막 줄의 항목으로 넣습니다. `lh`/`rlh`는 `Viewport::line`·`root`를 거쳐 `FontUnits`로 옵니다.
      남은 것은 `docs/ROADMAP-epic218.md`.
    - 219: `text-box-trim`. 값은 `style/src/text_box.rs`. 첫 줄과 마지막 줄의 줄 상자 높이 자체를 깎습니다(`layout_inline`의 `line_of`,
      `Aligner::trim`). 어느 자식의 줄인지는 부모가 `LayoutBox::trim`으로 내려보냅니다(`block.rs`의 `trim_children`). 다단은
      `LayoutBox::trim_cut`/`spare`로 단마다 깎습니다(`multicol.rs`의 `Long::parts`). 남은 것은 `docs/ROADMAP-epic219.md`.
    - 220: `margin-trim`. 값은 `style/src/margin_trim.rs`. 잘린 여백은 `LayoutBox::margins_off`에 표시하고 `style_of`가 0으로 돌려주므로
      여백을 읽는 모든 곳이 그대로 따릅니다. 블록은 레이아웃 전에 `margins::trim`이 정하고(세로쓰기 틀에 들어갈 때 다시), 플렉스와 그리드는
      줄과 칸이 정해진 뒤 각자 정합니다. 남은 것은 `docs/ROADMAP-epic220.md`.
    - 221: 크기 값 `stretch`. 레이아웃용 스타일 트리에서 `calc(100% - 바깥 여백·테두리·안쪽 여백)`으로 바꿉니다(`style/src/stretch.rs`,
      `principal_styles`에서 호출). 절대 위치 상자와 플렉스 항목의 교차축만 `LayoutBox::fill`에 실제 크기를 넣고 `style_of`가 읽습니다.
      백분율이 든 `calc()`의 높이 처리도 함께 고쳤습니다(`drop_percent`). 남은 것은 `docs/ROADMAP-epic221.md`.
    - 222: CSS 커스텀 하이라이트(`CSS.highlights`, `::highlight(이름)`). `Range`의 양 끝은 이제 `Document`에 있습니다(`add_range`/`range`).
      스타일은 `style/src/highlight.rs`가 칠할 때 글이 강조된 요소만 계산하고(`::selection`도 같은 길), 칠하기는 `paint/src/selection.rs`의
      `layers_of`(단어마다 겹친 층)와 `backgrounds`/`text`. 남은 것은 `docs/ROADMAP-epic222.md`.
    - 223: 살아 있는 `Range`. 노드 삽입·제거(`insert_before`, `detach`)와 글자 변경(`replace_data`)이 `Document::move_points`로 모든 `Range`와
      선택의 점을 옮깁니다. 글자 일부만 바꿀 때는 `set_character_data`(점을 0으로 보냄)가 아니라 `replace_data`를 써야 합니다.
      버려진 `Range`는 `Weak`로 알아내 비웁니다. 다른 프레임 노드의 이름은 `frames::with_owner`로 찾습니다. 남은 것은 `docs/ROADMAP-epic223.md`.
    - 224: 유니코드 분류(UAX #14)로 하는 줄바꿈. 두 글 사이에서 줄을 끊어도 되는지는 `layout/src/breaks.rs`의 `between` 하나가 정합니다
      (`rules_of`가 `line-break`·`word-break`·언어를 넘깁니다). ASCII 단어 안은 브라우저처럼 하이픈 뒤에서만 끊습니다.
      남은 것은 `docs/ROADMAP-epic224.md`.
    - 225: 스크롤 상태 컨테이너 쿼리(`scroll-state(stuck|scrollable|scrolled)`). 스타일이 컨테이너를 보는 값은 `style::container::Containers`
      (크기와 `ScrollState`) 하나이고 `layout::containers`가 상자를 창에 고정했다 풀며 잽니다. 스타일이 스크롤에 달렸는지는 `StyledTree::asks_scroll`로
      알아내, 그런 페이지만 스크롤할 때 다시 스타일을 만듭니다. 마지막 스크롤 방향은 `Document::scrolled_by`(사용자와 `scrollBy`만).
      남은 것은 `docs/ROADMAP-epic225.md`.
    - 226: 진짜 스크롤 스냅(그리기뿐이던 것을 스크립트·사용자·레이아웃이 일으키는 모든 스크롤로).
      쉬는 위치는 `layout/src/snap.rs`의 `Snapper`가 정합니다(두 축 함께, 큰 영역, `scroll-snap-stop`, 창 포함).
      새 레이아웃 뒤에는 `Snapper::stay`가 `Document::snapped`의 대상을 따라가고(`shown.rs` `snap_again`),
      `SnapEvent`·`scroll-state(snapped)`·`focus()`의 스크롤·포커스된 스크롤러의 키 스크롤도 여기서 들어왔습니다.
      `snapped`를 새로 정하는 곳은 `view.rs`의 `rested`입니다: 먼저 옛 대상을 지우지 않으면 밀린 레이아웃이 되돌립니다.
      남은 것은 `docs/ROADMAP-epic226.md`.
    - 227: CSS Anchor Positioning(에픽 71의 간이판을 교체). `anchor()`·`anchor-size()`가 든 선언은 글자 그대로 스타일에 두고
      (`AnchorData::pending`), 절대 배치 상자를 놓을 때 값을 넣어 스타일 사본에 적용(`layout/src/anchor.rs` `place`).
      `@position-try`·`flip-*`도 같은 사본에 적용해 처음 맞는 것을 고름. 절대 배치 상자는 명세 순서대로 한 번에 배치
      (`block.rs` `Absolutes`). 스크롤은 프레임 끝에 기억한 위치에서 이어 감(`anchor::remember`). `@container anchored()` 포함.
    - 228: 등록된 사용자 속성. `syntax`의 문법·값 검사·계산·보간은 `style/src/registered.rs`(값은 텍스트로 다루고 색·이미지·변형은
      그것을 받는 속성에 맡김). 글꼴 단위와의 순환 때문에 사용자 속성을 최대 세 번 계산(`custom.rs` `Stage`).
      `CSS.registerProperty()`는 맨 뒤에 붙는 `@property`만 있는 시트(`Cssom::registered`). 사용자 속성의 색은 쓴 그대로 보관합니다.
    - 229: `::part()`·`exportparts`·`:host-context()`·`:has-slotted`. 안쪽 트리의 요소에 닿는 규칙은 `foreign_rules`가 모으고
      (`context`가 음수면 바깥 트리), `Scoped::parts`에 따로 모아 둡니다. `@keyframes`는 선언이 있는 트리부터 찾음(`Animation::tree`).
    - 230: 선언적 섀도 루트(`setHTMLUnsafe`·`parseHTMLUnsafe`·`getHTML`, `ShadowFlags`)와 섀도 트리의 시트. `<link>`·`@import`는
      `shadow_sheets()`가 읽어 `Document::shadow_sheet`에 두고 `parse_files`가 캐스케이드 순서로 합침. `NodeIterator`의 위치는 문서가 가짐(`Document::walk`).
    - 231: CSSOM(`css/cssom`)과 중첩 규칙의 순서. 선택자·식별자·미디어의 글은 `css/src/parser/text.rs`가 토큰으로 만듦. 규칙 안의 선언·중첩 규칙·at-규칙은
      적힌 순서대로 센다(`parser.rs`의 `flatten`). 선언 블록이 받는 속성은 `style.rs`의 `Kind`가 정함. `text/css`가 아닌 시트는 쿼크 모드의 같은 출처 말고는 거절.
    - 232: `moveBefore()`(네이티브, `Document::move_before`가 `moving` 동안 상태를 지킴), `DOMParser` 문서의 URL·기준 주소·쿼크 모드(`parsed_docs`),
      XML 엔티티(`html/src/xml.rs`의 `expand`, 깊이와 길이 상한), 스크립트의 선택자는 `parse_selectors`. 콜백의 창은 `frames::home`. `:target`은 `DOMContentLoaded` 직전에 정함.
    - 233: 프레임의 이력(`js/src/dom/joint.rs`의 `Joint`, 최상위 영역이 가짐). 단계 번호가 `PushState`의 `id`라서 셸의 뒤로 가기도 프레임을 거침.
      이동은 `navigation.rs`의 `to`(스크립트)·`follow`(링크)와 `frames.rs`의 `load_frame`, 순회는 `go_to`. 떠날 때의 이벤트는 `frames::before_unload`·`unload`, 셸은 `Doc::leave`.
      `history.go()`는 줄을 섬(`Joint::queue`). 204·205는 `LoadError::Http`로 와서 아무것도 바꾸지 않음.
    - 234: 뷰 전환(`document.startViewTransition()`). 가상 요소는 어느 트리에도 없는 노드(`dom/src/transition.rs`의 `Document::transition`)이고 `composed_children`에서만 루트 요소의 끝에 보임.
      단계는 `js/src/dom/view_transition.js`, 이름 찾기와 스타일은 `view_transition.rs`, 그림은 표시 목록으로 남김(`paint/src/transition.rs`). 콜백이 도는 동안은 `held`를 그림.
      UA 시트에 `:root`를 쓰면 스타일 캐시가 꺼지므로 `html`로 씀.
    - 235: 2D canvas의 나머지와 워커에서 그리는 canvas. 글꼴은 `style/src/canvas.rs`가 CSS로 해석하고, 글자를 그릴 때 함께 기록함. 레이어가 열려 있으면 그 안은 보이지 않음. `blur()`·`drop-shadow()`의 값은 표준편차(전에는 절반으로 그림).
    - 236: `@counter-style`, 카운터, 목록 마커. 카운터는 cascade가 아니라 스타일이 정해진 뒤 한 번의 순회(`style/src/counters.rs`의 `fill_in`, `list_numbers`)로 계산함. `content`는 부분(`ContentParts`)을 보관하고 텍스트는 그 순회가 채움. 블록이 아닌 첫 상자 옆 마커는 `li`의 마지막 자식이며 `hang_marker`가 첫 기준선에 맞춤.
    - 237: css-text. `text-autospace`·`word-space-transform`는 줄 나눔 전에 항목 목록을 바꾸는 단계(`layout/src/autospace.rs`의 `part`, `separate`, `join`). 아랍 문자 등은 조각마다 앞뒤 글자(`RunForm::beside`)를 셰이퍼에 문맥으로 넘겨 요소·줄 경계를 넘어 이어짐. 문자 참조 표는 전체 2,231개.
  - 요청 범위 밖은 고치지 않고 보고만 합니다.
  - 알려진 한계를 남길 때는 `// shortcut: <한계>, <언제 고칠지>` 주석을 답니다.
  - 마일스톤 코드에는 `// E90-M2: …`처럼 에픽 번호 주석을 다는 것이 관례입니다.
  - 답변 끝에 "생략한 것과 위험"을 한두 줄로 적습니다.
- **포맷:** 저장소 전체가 rustfmt-clean이 아닙니다.
  - `cargo fmt`를 전체에 돌리면 수백 군데가 바뀌므로 **금지**입니다.
  - `cargo fmt --check` 출력 중 자기가 바꾼 hunk만 손으로 맞춥니다.
- **UA 스타일시트(`style/src/ua.rs`)에 의사 클래스를 쓰지 않습니다.** 쓰면 cascade
  캐시가 꺼져 다음 테스트 3개가 깨집니다: `cascade_cache_shares_identical_list_items`,
  `cascade_cache_keys_on_disabled_state`, `is_plain_keeps_cache_on`.
  - 예: `a:any-link` 대신 `a[href]`.
- 외부 사이트에서 받은 HTML/CSS는 저장소에 커밋하지 않습니다. 재현은 §4.3처럼
  내려받아 로컬에서만 합니다.
- 사용자 정보(이메일 등)를 외부 요청에 넣지 않습니다.

## 3. 에픽 진행 방식

사용자의 기본 지시는 "다음 에픽을 계속 진행하고, 에픽은 하위 에이전트들이 **병렬로**
구현할 수 있게 계획하라"입니다.

1. **M1 = 계획 + 공용 인터페이스** (직접 작성).
   - `docs/ROADMAP-epicNN.md`: 배경, 인터페이스, 마일스톤 표
     (Scope / Files / Done-when / Status ⬜✅), 비목표.
   - 병렬 작업이 서로 막히지 않도록 공용 타입·함수를 먼저 넣고 PR로 머지합니다(§2).
2. **M2…Mn = 병렬 구현.** 서로 **다른 파일**을 맡는 격리 워크스페이스 하위 에이전트로 나눕니다.
   - Flowmux 모드 확인: `python3 ~/.gemini/skills/flowmux-team/scripts/team.py context`
     (또는 `~/.claude/skills/flowmux-team/scripts/team.py context`).
     현재 워크스페이스는 `inline` 모드이므로 네이티브 하위 에이전트(`invoke_subagent`,
     `Workspace: "share"`)를 사용합니다.
   - 각 에이전트에게 지시할 내용:
     - 자기 소유 파일만 수정합니다.
     - 테스트는 자기 파일 끝의 `#[cfg(test)] mod eNN_tests`에 넣습니다.
       (`layout/src/lib.rs`에 넣으면 머지 충돌이 납니다.)
     - 검증 루틴(§1)을 돌립니다.
     - 커밋은 한 번만 하고 푸쉬하지 않습니다. 같은 커밋에서 자기 로드맵 칸을 ✅로 바꿉니다.
     - 통합이 쉽도록 `git format-patch -1 HEAD --stdout > /tmp/eNN-mK.patch`도 저장합니다.
     - 보고서에 커밋 해시, 바꾼 것, 남긴 한계, 통합자가 알아야 할 것을 적습니다.
3. **통합 적용.** `git am --3way /tmp/eNN-mK.patch`로 순서대로 적용합니다.
   `docs/ROADMAP-epicNN.md` 표 행 충돌만 `git checkout --ours` + `sed`로 해결합니다.
   적용 후 하위 에이전트를 종료(`kill_all`)해 격리 워크스페이스를 정리합니다.
4. **마지막 M = 통합** (직접 수행).
   - 전체 테스트를 돌립니다.
   - `cargo build` 후 골든 PNG를 비교합니다.
   - 예제 `docs/examples/eNN.html`을 렌더해서 눈으로 확인합니다.
   - 창 스모크 테스트를 합니다.
   - 릴리스 bench 결과로 `docs/BENCH.md`를 갱신합니다.
   - 로드맵에 "Found and fixed during Mn"을 기록합니다.
   - PR을 올리고, 리뷰하고, CI가 통과하면 머지합니다(§2).

### 성능 측정 요령

이 PC는 다른 빌드 때문에 부하 평균이 20–30까지 오르고, 그러면 bench 값이 2–3배 흔들립니다.
`perf`는 권한이 없습니다(`perf_event_paranoid=4`). 회귀 여부는 아래 방법으로 봅니다.

- 비교할 바이너리들을 복사해 두고 **번갈아** 실행합니다.
- 사용자 CPU 시간 차이로 프레임당 비용을 구합니다.
  ```sh
  a=$({ /usr/bin/time -f %U ./starfish-X bench page.html --frames 2   >/dev/null; } 2>&1 | tail -1)
  c=$({ /usr/bin/time -f %U ./starfish-X bench page.html --frames 302 >/dev/null; } 2>&1 | tail -1)
  # 프레임당 ms = (c - a) / 300 * 1000
  ```
- 어디서 시간을 쓰는지는 gdb 샘플링으로 봅니다(`ptrace_scope=1`이라 붙기는 안 되고 gdb가 부모여야 함):
  `bench`를 gdb 아래에서 실행하고 `handle SIGUSR1 stop print nopass`, 밖에서 주기적으로 `SIGUSR1`을 보내
  멈출 때마다 `bt`. 스크립트: scratchpad `e91/pmp.sh <바이너리> <페이지> <샘플 수> <워밍업 초>`.

## 4. Epic 105 완료 요약

상세 내용은 `docs/ROADMAP-epic105.md`, `docs/design/E105-M{2,3,3b,3c,4,5}.md`, 사용법은 `docs/EMBEDDING.md`에 있습니다.

- **구조:** `Shell`(입력 → 출력, 창 없음)을 `WebView`가 감싸고 창(`cli/src/window.rs`)·CDP·testdriver·C ABI가 그 위에 있습니다. 한 스레드.
- **스크립트 접근:** `js/src/inspect.rs`(`evaluate`, `call_function_on`, 원격 객체 표). 자동화가 넣는 함수는 `Setup::bindings`.
- **살아 있는 뷰포트:** `js/src/dom/view.{rs,js}`. 스크립트의 레이아웃은 페이지의 글꼴로 잽니다.
- **자동화 확인:** Puppeteer / Playwright 스크립트는 저장소에 없습니다(의존성). CDP는 `crates/cdp/tests`의 WebSocket 클라이언트가 확인.
- **testdriver:** 목록 종류가 하나 늘었습니다(`tests/wpt/lists/testdriver/`). 실제 시간으로 돌아 느립니다. 없는 것: 끌어다 놓기(터치·펜은 Epic 177부터).
- **Boa:** 0.21은 `Set` 순회 중 GC가 돌면 panic해 0.22로 올렸습니다. 올릴 때마다 `third_party/boa_ast`, `boa_parser`, `boa_engine`도 같은 판으로 바꾸고
  `crates/js/tests/boa_patches.rs`를 돌릴 것. 기본 기능 `temporal`은 4 MB라 껐습니다.

## 4⁗⁗‴. Epic 104 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic104.md`("Results (M6)"), `docs/design/E104-M{2,3,4,5}.md`, `docs/BENCH.md`("Memory", "Build sizes")에 있습니다.

- **측정:** `bench <페이지> --frames 3 --memory`가 최대 RSS와 하위 시스템별 추정치를 출력. 새 캐시나 큰 필드를 추가하면 그 crate의
  `memory.rs`에도 넣어야 합니다. Boa 힙은 잡히지 않음(Wikipedia 약 52 MB, 프레임 다음으로 큼).
- **글리프:** `glyph::rasterize`는 fontdue 0.9.3과 바이트가 같아야 합니다(테스트가 내장 글꼴 전체를 비교). 4 MB 넘는 글꼴과 합성
  기울임은 예전처럼 tiny-skia. 설치된 글꼴까지 비교: `cargo test --release -p starfish-paint --lib installed_faces -- --ignored`.
- **캐시:** 글리프·shape는 `Lru`(두 세대), 디코딩된 이미지는 화면에 없는 것만 32 MB 초과 시 오래된 순으로 버리고 다시 받음.
- **레이어:** `cli/src/main.rs`의 `map_large_blocks`(glibc 전용)가 페이지 크기 pixmap을 매번 새 매핑으로 받게 함. 대가로 Wikipedia
  전체 페이지 `render`가 40→47 ms.
- **feature:** `js`, `canvas`, `svg-filters`, `workers`, `websocket`, `wasm`, `web-fonts`(모두 기본 켜짐). 최소 빌드는
  `cargo build -p starfish-cli --no-default-features`(15.0 MB, 기본 27.6 MB). `js`가 없으면 `paint/src/nojs.rs`가 `starfish_js`를 대신하므로
  세션의 공개 타입을 바꾸면 거기도 고쳐야 하고, 그 기능의 테스트에는 `#[cfg(feature = …)]`를 붙입니다. CI `minimal` 잡이 확인.
- **CI:** Epic 98부터 Clippy 단계가 계속 실패해 골든 검사가 건너뛰어지고 있었음. 고쳤으니 푸시 전에 `ci.yml`의 Clippy 명령을 돌릴 것.

## 4⁗⁗″. Epic 103 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic103.md`("Design", "Results (M6)"), `docs/design/E103-M{2,3,4}.md`, `docs/BENCH.md`("One mutation")에 있습니다.

- **프레임 경로:** `sync`가 이전 프레임을 `Page::stale`로 물리고 바뀐 노드를 기록 → `restyle_stale`(`paint/src/mutation.rs`)이
  그 프레임의 스타일을 `restyle_mutation`으로 고침 → 손상이 `Repaint` 이하이고 상자를 건드린 노드가 없으면 레이아웃·목록을 유지하고
  바뀐 행만 래스터(`paint_only.rs`), 아니면 `relayout`이 박스 트리를 패치하고 손상이 닿지 않는 블록은 이전 박스를 가져옴.
- **손상 분류:** `ComputedStyle::damage`는 `REPAINT_FIELDS` / `REFLOW_FIELDS` 표로 판정, 표에 없는 필드(나중에 추가되는 것 포함)는 `Rebuild`.
  레이아웃이 새 필드를 읽게 되면 표를 같이 고쳐야 함.
- **자체 검증:** `STARFISH_CHECK_INCREMENTAL=1`이면 증분 단계마다 처음부터 다시 계산해 다르면 panic. 증분 경로를 고치면
  `for p in docs/examples/*.html; do STARFISH_CHECK_INCREMENTAL=1 ./target/release/starfish bench $p --frames 3; done`.
  단계별 시간은 `STARFISH_FRAME_TIMES=1`.
- **전체 렌더는 그대로:** `Page::render` / `render_rows`는 항상 처음부터 계산(WPT·golden은 증분 경로를 지나지 않음).
- **알려진 한계:** 투명 → 유색 배경은 reflow, 테이블·flex 하나로 된 페이지는 부분 레이아웃 이득 없음, 애니메이션(스크립트·SMIL)·
  컨테이너 쿼리·shadow tree·`@scope` 페이지는 전체 스타일, 병합된 트리에서 무작위 변이 검증과 WPT 재측정은 하지 않음.

## 4⁗⁗′. Epic 101 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic101.md`("Design", "Results (M6)")와 `docs/WPT.md`("Epic 101 — milestone runs only")에 있습니다.

- **구조:** 선택은 `Document`의 상태(`DocSelection { anchor, focus }`, 입력 칸은 `TextSelection`)라서 스크립트·렌더·셸이 같은 값을 봄.
  `Page::select`가 `selectionchange`까지 발화. 위치↔좌표는 `Page::position_at` / `position_rect`(`paint/src/selection.rs`, 마지막 렌더의
  레이아웃을 `Page`가 보관). 편집은 `dom/src/editing.rs`의 순수 함수를 호스트(`Page::insert_text` 등)와 `execCommand`가 같이 씀.
- **셸:** `cli/src/select.rs`(포인터 선택), `clipboard.rs`(`SystemClipboard`는 `wl-copy`/`xclip`/`xsel` 실행, 없으면 메모리),
  `popup.rs`(`<select>` 목록 오버레이, composition). `Input`에 `ctrl`, `composition`; `Key`에 `A/C/X/V/Escape`.
- **알려진 한계:** 선택 변경마다 재동기화·재렌더(큰 페이지 비용 미측정), iframe 안 선택 없음,
  선택 여부는 `selected` 속성 하나, 실제 IME 없음(minifb), `createProcessingInstruction` 없음, 통합 후 WPT 미측정.
- **수동 확인 절차(아직 아무도 해 보지 않음):** `xclip`·`xsel`·`wl-clipboard` 중 하나를 설치한 뒤
  `cargo run -- open docs/examples/e101.html`.
  1. 문단 위를 드래그 → 파란 하이라이트(둘째 문단은 노랑). 더블클릭 = 단어, 트리플클릭 = 문단, Shift+클릭 = 확장.
  2. Ctrl+C 후 터미널에서 `xclip -selection clipboard -o`(또는 `wl-paste`)가 선택한 글자를 출력.
  3. 입력 칸 클릭 → Shift+Left 여러 번(선택 표시) → Ctrl+X → 다시 Ctrl+V 두 번. Ctrl+A 후 글자를 치면 전체가 바뀜.
  4. 편집 상자 클릭 → 타이핑, Backspace, Enter(새 문단), Ctrl+A / Ctrl+X / Ctrl+V.
  5. `<select>` 클릭 → 목록이 뜸. 위·아래 키, Enter로 선택, Esc로 닫힘(창은 닫히지 않아야 함).
  6. Ctrl을 누른 채 글자를 쳐도 입력되지 않음. 자세한 클립보드 절차는 `docs/design/E101-M3.md` "Manual check".

## 4⁗⁗. Epic 99 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic99.md`("Design", "Results (M6)")와 `docs/WPT.md`("Epic 99 — milestone runs only")에 있습니다.

- **구조:** 스크립트가 있는 페이지의 프레임은 부모 Boa 컨텍스트 안의 realm(문서·`DomState`는 프레임별). 렌더는
  `ScriptSession::frames()` / `ScriptOutcome::frames`의 `FrameSnapshot`으로 자식 `Page`를 만들고(스크립트 재실행 없음),
  스크립트 없는 페이지의 프레임은 렌더가 직접 불러옴. 자식은 픽스맵으로 렌더해 content box에 이미지처럼 그림.
- **입력:** 프레임 노드는 부모 `Page`에서 `1 << 31` 이상의 `NodeId` 핸들. realm 프레임 이벤트는
  `ScriptSession::dispatch_*_in_frame(path, …)`. `sandbox`는 프레임 문서 CSP의 `sandbox` 정책으로 처리.
- **메시지:** 보낸 창은 `frames::enter`/`leave`가 알려 줌(Boa가 호출자 realm을 공개하지 않음).
- **알려진 한계:** 받아들인 회귀 6건(`body-margin-*`), 교차 realm `eval` 패닉 가능성, 자식 변경 시 부모 전체 재렌더,
  프레임 거부 판정 코드 2벌, 통합 후 WPT 미측정.

## 4⁗‴. Epic 100 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic100.md`("Results (M6)")와 `docs/WPT.md`("Epic 100 — milestone runs only")에 있습니다.

- **새 모듈/진입점:** `style`의 `AnimationOverrides`/`apply_overrides`/`parse_easing`, `ScriptSession::animation_overrides`,
  `Page::apply_overrides`(SMIL 아래에 스크립트 효과), `paint/src/{svg_filter,smil}.rs`, `js/src/dom/{animation.rs,animation.js,canvas.js}`,
  `FilterFn::Url`(그래서 `FilterFn`은 `Copy`가 아님), paint가 js에 등록하는 canvas 래스터라이저 훅.
- **동작 변화:** SMIL이 있는 페이지는 프레임마다 문서를 복제해 샘플 값을 써 넣음. 스크립트/SMIL 애니메이션이 있으면 비정적
  (창이 매 프레임 다시 그림). `drawImage(div)`는 TypeError. 크기 0 사각형을 더는 1px로 그리지 않음. 뜨는 중인 워커는 무작업 아님.
- **알려진 한계:** 받아들인 회귀 3건(WPT.md), SMIL 스크립트 API 없음, `getComputedStyle`이 애니메이션 값을 못 봄,
  필터 비용(드롭 섀도 11 ms), 통합 후 WPT 미측정.

## 4⁗″. Epic 102 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic102.md`("Results (M6)")와 `docs/WPT.md`("Epic 102 — testharness only")에 있습니다.

- **새 모듈/진입점:** `js/src/tasks.rs`(`TaskSource`, `register`; `lib.rs` `settle`/`run_external`), `net/src/{websocket,sse,csp}.rs`,
  `js/src/dom/{websocket,eventsource,csp}.rs`(+ `.js` shim), `js/src/worker/`, `Resource::headers`, `NetRequest::site`,
  `Document`의 CSP 정책, WPT 러너의 ws 포트 고정(8001+offset)과 `STARFISH_WPT_CA`.
- **동작 변화:** 소켓·워커가 살아 있으면 렌더가 기다림(무작업 3 s, 전체 10 s), 그동안 타이머는 실제 시간으로 실행.
  문자열 `setTimeout("code")`가 실행됨(전에는 무시). CSP에 막힌 `style=""`은 DOM에서 제거됨.
- **알려진 한계:** reftest/crashtest 미재측정, `wss:` WPT 변형, `onopen` 등 핸들러 순서, MessageChannel·SharedWorker 없음,
  EventSource `close()`가 막힌 read를 못 끊음, CSP 리포팅·`strict-dynamic` 없음, 창 모드 수동 확인 안 함.

## 4⁗′. Epic 98 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic98.md`("Results (M6)")와 `docs/WPT.md`("Epic 98: what moved")에 있습니다.

- **새 모듈/진입점:** `net/src/encoding.rs`(`decode_html`, `decode_subresource`), `net/src/blob_store.rs`(`blob:` URL 저장소,
  프로세스 전역), `NetRequest`/`NetResponse`·`ResourceLoader::request`(`RouterLoader`가 http(s)/`blob:`/`data:`/`file:` 분기),
  `js/src/dom/{encoding.rs,blob.rs,blob.js,fetch.js,xhr.js}`, `Page::load_encoded`/`load_live_encoded`, `Document`의 인코딩 이름.
- **동작 변화:** `file:` 문서도 meta prescan(유효한 UTF-8이고 Content-Type이 없으면 UTF-8 유지), XHR은 JS shim으로 비동기
  가능, `fetch`가 `Referer`를 보냄, `el.style`이 적용 못 하는 유효값(`fit-content` 등)을 유지, Fetch shim 로드에 렌더당 약 15 ms.
- **알려진 한계:** WPT.md의 "passed before and fails now"(referrer 리다이렉트 16 서브테스트 등), `Referrer-Policy` 헤더·
  스크립트가 넣은 meta 무시, `ReadableStream` 없음(`Response.body`는 최소 객체), preflight 캐시 없음, release bench 미측정.

## 4⁗. Epic 107 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic107.md`("Results (M7)")와 `docs/WPT.md`("Epic 107: what moved")에 있습니다.

- **새 모듈/진입점:** `html/src/xml.rs`(`parse_xml`; `Page::load*`가 확장자 `.xht`/`.xhtml`/`.xml`에 사용),
  `js/src/dom/{interfaces.js,interfaces.rs,members.rs}`(인터페이스 객체), `Stylesheet::imports` + paint `push_with_imports`,
  `ComputedStyle::order`, `starfish_style::declaration_valid`(값 검증 프로브).
- **동작 변화:** `new Event()`는 기본으로 bubble 안 함, 조상 노드 `append`는 `HierarchyRequestError`, `el.style.color`는
  `rgb(…)`로 읽힘, 잘못된 `el.style` 값은 무시, `<br>`이 줄을 바꿈, `pt` 단위 적용으로 HN 사본이 짧아짐.
- **알려진 한계:** WPT.md의 "passed before and fails now" 목록(가짜 통과가 드러난 것 + 미분류 reftest 28건),
  cascade가 일부 잘못된 값을 받아들임, `innerText`는 레이아웃 무관, `click()` 기본 동작 없음, `execution-timing/112`
  (async 스크립트가 DOMContentLoaded 전에 실행).

## 4‴. Epic 97 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic97.md`("Results (M7)")와 `docs/WPT.md`에 있습니다. 커밋: `bc76419`(M1), `2114e1b`(M5 CI),
`0b3fc60`(M6 PARITY), `209a697`(serve 런처·`--port-offset`), `2c25807`(M4), `60ba27d`(M3), `52108c5`(M2), `606a2fb`·`ea76d1f`
(정리·포트 대기), M7(통합).

- **엔진 쪽 변경:** `net`이 WPT 테스트 호스트를 127.0.0.1로 해석(`RouterLoader::for_wpt`, 숨은 `render --wpt`),
  `js`의 `self`/`parent`/`top` = window(M2; iframe도 최상위 window — shortcut).
- **골든 기준:** 이제 `tests/golden/demo.png`(CI가 비교). `docs/examples/demo.png`는 여전히 Epic 1 시절 파일입니다.
- **알려진 한계:** HTTPS(8443)·HTTP/2 테스트 URL은 Error; 끝까지 지워지지 않는 `reftest-wait`/`test-wait`는 감지 못 함;
  reftest 참조는 2단계 체인까지; 자식이 시간 초과로 죽으면 서브테스트 결과를 잃음.

## 4″. Epic 96 완료 요약 (이전)

상세 내용과 남은 한계는 `docs/ROADMAP-epic96.md` "Results and leftovers"에 있습니다. 커밋: `ad6ea68`(M1),
`54617ef`(M4 계산 스타일 공유), `f438cf1`(M5 타원 모서리·text-shadow 목록), `993cf41`(M6 레이아웃 스타일 빌림),
`47672ea`(M2 jQuery), `60afc5d`(M3 뷰포트 래스터), M7(통합). 통합 때 발견한 문제는 없었습니다.

- **바뀐 동작:** `querySelectorAll` 등이 파싱 못 하는 셀렉터에 `SyntaxError`를 던짐(우리 파서가 버리는 유효 셀렉터 포함);
  잘못된 그림자가 섞인 `text-shadow`는 선언 전체 무시; 셸은 `Doc::render(width, seconds, rows)`처럼 행 범위를 받음.
- **M3 완료 조건 미달 한 가지:** Wikipedia 창 프레임 전체는 약 23–35 %만 싸짐(래스터는 85 %). 나머지는 스타일·레이아웃·
  디스플레이 리스트.

## 4′. Epic 95 완료 요약 (이전)

상세 내용은 `docs/ROADMAP-epic95.md`에 있습니다. (Epic 94는 `docs/ROADMAP-epic94.md`.)

### 4.1 커밋 내역 (`7d795f7` → M7)

| 커밋 | 마일스톤 | 요약 |
|------|---------|------|
| `7d795f7` | E95-M1 | 계획 |
| `54c3603` | E95-M4 | flex 항목인 flex 컨테이너가 받은 크기를 자기 확정 높이로(`layout_flex`의 `def_h`), 위치 지정 조상 없는 abs는 뷰포트 기준, `AlignItems/AlignSelf::Normal`(grid 대체 요소는 start), stretch가 min/max 존중 |
| `7aad8c6` | E95-M3 | `box_shadow: Vec<BoxShadow>`(+`inset`), 바깥은 뒤에서부터·inset은 배경 위 테두리 아래, `draw_inset_shadow`, 목록 보간 |
| `574bebd` | E95-M6 | `dom/script.rs`: `createElement`로 만든 `<script>`가 삽입되면 실행(인라인 즉시, 외부는 로더로 받아 순서대로 + `load`/`error`), `currentScript`, `script.text/type` |
| `e8b176f` | E95-M5 | `DecorationBoxes`(장식 상자별 최대 4개), 물결/점선/파선 무늬를 x=0에 고정, `deco_trail_boxes`로 상자 안 끝 공백·상자 사이 간격 |
| `54fff0e` | E95-M7 | `</head>` 뒤 head 요소의 내용 유실 수정(아래 §4.2) |
| `814db88` | E95-M2 | `restyle_interaction`: 상태가 바뀐 요소와 비주어 compound가 닿는 범위만 재스타일·비교, `StyledTree::unsampled`(애니메이션 전 스타일), `Frame`이 `Interaction`·시각·변이 버전 보관, 불확실하면 전체 경로 |
| M7 | E95-M7 | 통합: §4.2, `docs/examples/e95.html`, `BENCH.md` |

### 4.2 통합(M7)에서 발견해 수정한 것

- **`</head>` 뒤의 `<script>`/`<style>`이 내용을 잃음** (`tree_builder.rs`): AfterHead 모드가 head를 다시 열고 시작 태그를
  처리한 뒤 head와 방금 연 script를 함께 꺼내, 내용이 body 텍스트가 되고 빈 script는 실행되지 않았습니다. 다시 연 head를
  그 요소가 닫힐 때까지 유지합니다.
- **증분 재스타일을 병합 후 실사이트에서 검증**: HN(694), rust-lang.org(191), Wikipedia(3794)의 모든 hit box에 hover한
  `render_changed` 프레임이 전체 렌더와 같음(임시 테스트, 커밋 안 함 — 다시 하려면 `paint/src/lib.rs` e95_tests의
  `hover_all`을 로컬 사본에 적용).

### 4.3 재현 자료 및 참고 수치

**실사이트 로컬 사본 만들기** (커밋 금지, 작업 폴더에서):

```sh
mkdir -p hn && cd hn
curl -s https://news.ycombinator.com -o hn.html
curl -s https://news.ycombinator.com/news.css -o news.css
curl -s https://news.ycombinator.com/triangle.svg -o triangle.svg
python3 -c "import re;s=open('hn.html').read();open('local.html','w').write(re.sub(r'href=\"news.css[^\"]*\"','href=\"news.css\"',s))"
cd .. && mkdir -p rl && cd rl
curl -sL https://www.rust-lang.org -o index.html
for f in $(grep -o '/static/styles/[^"]*\.css' index.html); do curl -sL "https://www.rust-lang.org$f" -o "$(basename $f)"; done
python3 -c "import re;s=open('index.html').read();s=re.sub(r'href=\"/static/styles/([^\"]+)\"',r'href=\"\1\"',s);s=s.replace('src=\"/static/images/','src=\"https://www.rust-lang.org/static/images/');open('local.html','w').write(s)"
```

Wikipedia 사본은 `docs/ROADMAP-epic90.md` "Test pages"에 있습니다. 요소 위치는
`<script>console.log(el.getBoundingClientRect().top)</script>`를 붙여 `render`의 `[console]` 출력으로 읽습니다.

**참고 수치** (Epic 95 이후 릴리스, width 800, 전체 표는 `docs/BENCH.md`):

| 페이지 | 프레임당 렌더 (median) |
|--------|------------------------|
| `docs/examples/demo.html` | 0.4 ms |
| `docs/examples/e82.html` | 2.3 ms |
| `docs/examples/e92.html` | 1.3 ms (첫 렌더 53 ms) |
| HN 로컬 사본 (800×1469) | 16 ms, hover 0.0 ms |
| rust-lang.org 로컬 사본 | 20 ms, hover 0.5 ms |
| Wikipedia 로컬 사본 (800×8925) | 51 ms, hover 0.7 ms (증분 재스타일), load 약 1.5 s (동적 모듈 스크립트 실행) |
| blend 상자 50개 / blur 그림자 상자 50개 | 10 ms / 18 ms (이전 158 ms / 1.1 s) |
| `overflow:hidden` div 60개 | 3.8 ms (이전 100 ms) |
| HN 원격 `render` 벽시계 | 1.45 s (이전 1.62 s, 문서 자체가 약 0.7 s) |

## 5. Epic 96+ 백로그 (조사된 것)

- **스크립트 / DOM:** Wikipedia 남은 오류: `PerformanceObserver` 없음, MediaWiki 로더 콜백의
  "not a callable function"(미추적); `createHTMLDocument`로 만든 노드의 `ownerDocument`가 붙기 전엔 주 문서; 복제(`cloneNode`)·`createContextualFragment` 스크립트 미실행; 이미 삽입된
  빈 script에 `src`를 넣어도 시작 안 함; `async` 무시(삽입 순서); `Range.insertNode` 미처리; fragment 파싱 context element 없음;
  `annotation-xml` scope 경계 아님.
- **성능:** 렌더(Wikipedia 51 ms)는 선택자 매칭(`RuleIndex::matches` 약 20 %), 요소마다 의사 요소 검사, 이전 프레임
  `ComputedStyle` 해제, 래스터가 대부분. hover는 0.7 ms(대부분 매 호출 cascade 캐시·규칙 인덱스 재구성). 넓은 규칙
  (`:not(:hover) > x`)은 문서 대부분을 재스타일; 상태를 쓰는 `@container` 규칙도 E204부터 따라갑니다.
- **페인트:**
  - 둥근 inset 구멍 반지름이 선형 축소; 타원 반지름은 전환/애니메이션에서 가로만 보간; 안쪽 반지름은 얇은 테두리 기준.
  - 둥근/소수 좌표 border box의 AA 가장자리 픽셀에는 바깥 그림자가 남음(E94-M3 shortcut).
  - 장식 상자 4개 초과 시 가장 바깥 것 버림; `a<u> b</u>`의 앞 공백; 밑줄 위치·오프셋은 글자 자신의 스타일; 파선 상수가
    `raster.rs`와 중복.
  - SVG mask 내용은 전체 크기 스크래치에 그림; SVG 배경 타일은 `background-blend-mode` 무시·타일마다 재생성;
    `space`/`round`와 다른 키워드의 쌍(`space no-repeat`), `mask-repeat`의 `space/round` 미지원.
- **레이아웃:**
  - 퍼센트 높이의 남은 경우: 여러 줄 flex·높이가 auto인 컨테이너의 stretch 항목은 불확정(§9.4 11단계 재배치 없음, 내용으로
    정해진 줄 높이 포함); grid 대체 요소에 한 축만 명시 `stretch`면 다른 축 비율 미조정; grid `aspect-ratio` 높이가 min/max
    무시; 표 행의 auto 판정이 행 자신의 `height`만 봄; 루트 높이 계산이 abs/fixed·transform 무시; 인라인 상대 위치 오프셋 퍼센트.
  - 인라인 안 float는 줄을 나눈 뒤 놓여 앞 내용 옆에 자리가 없어도 아래로 내려가지 않음; li 첫 블록이 flex/table/float면
    마커 없음; abs 상자는 줄에 실린 경우만 정적 위치; 인라인 안 float는 고유 폭 계산에서 빠짐.
  - flex: 높이가 정해진 세로 컨테이너엔 자동 최소 높이 없음; 세로 `flex-wrap` + `max-height` 줄바꿈 없음.
  - 대체 요소: `calc()` 퍼센트 높이는 폭 기준; `list-style-image`와 같은 src의 `<img>`를 marker로 오인(`display.rs` `role()`).
  - `flex.rs` / `table.rs`의 로컬 `clone()` 우회(E89-M3/M4)는 정리할 수 있습니다.
- **스타일 / 힌트:** `hints.rs`가 힌트 있는 요소마다 작은 스타일시트를 파싱합니다.
- **인라인 장식의 한계:** 가장자리가 별도 줄 항목이라 그 앞 공백에서 줄이 끊길 수 있고, 가장자리가 있는 줄에는
  bidi/justify가 적용되지 않습니다.
- **그 밖의 렌더링 결함:** 한중일 문자만 있는 양쪽 정렬 줄이 한 글자 정도 모자람; canvas 기울임체에 shear 없음;
  `pre-line`이 인라인 요소를 가로질러 공백을 잘라냄; `background` 위치의 오른쪽/아래 기준 길이 오프셋은 버림.
- **기능 후보:** 확대한 화면을 그 배율로 그리기, CDP의 응답 단계 가로채기.

## 6. 이 PC에만 있는 것

- 작업 메모리: `~/.claude/projects/-home-bwikbs-workspace-work-lwe-work2-starfish-rs/memory/`.
- Epic 96 작업 폴더 `/tmp/claude-1000/s/814874231152/scratchpad/`: `e96before/`(이전 릴리스·디버그 바이너리), `starfish-e96`,
  `bench96.txt`, `cmp/`(예제 전후 렌더), `plan.txt`(Epic 97–106 계획 문서 텍스트), `hn/`·`rl/`·`wk/` 사본.
- 임시 작업 폴더(`/tmp/claude-1000/s/516009643522/scratchpad/`)는 재부팅하면 사라질 수 있습니다.
  - `hn/`, `rl/`, `wk/`: 실사이트 로컬 사본(HN에는 `triangle.svg` 포함)
  - `e95before/`: Epic 95 이전 릴리스 바이너리(`starfish`)·예제/실사이트 렌더(`ex/`, 기본 폭 800; 실사이트는 1000),
    `e95after/`: 이후 (`e94before/`·`e93before/`는 이전 에픽 것, `e94before/prof-wk.txt`는 Epic 94 이전 Wikipedia 프로필)
  - `e91/`: 재현 페이지, `pmp.sh`(gdb 샘플링 프로파일러); `e92nd/`: Epic 92 통합 재현 페이지(`lk.html` 자물쇠 아이콘)
  - `demo.png`: `demo.html` 골든 PNG, `ovf2.html`: clip 60개 성능 페이지, `pick.sh`: 체리픽 스크립트
