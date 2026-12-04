# 인수인계 — starfish-rs (2026-12-04 기준)

이 문서는 이 저장소 작업을 이어받는 에이전트를 위한 것입니다. 맨 위부터 읽으면
"지금 어디까지 했고, 다음에 무엇을 어떻게 하며, 무엇을 지켜야 하는지"를 알 수
있게 정리했습니다. 계획의 원본은 `docs/ROADMAP-epic89.md`이고, 이 문서는 그
계획에 없는 맥락(조사 결과, 함정, 작업 방식, 미완성 작업)을 담습니다.

## 0. 현재 상태 요약

- 저장소: `git@github.com:bwikbs/starfish-rs.git`, 브랜치 `main` (`origin/main`과 같음).
- 마지막 기능 커밋: `11c2099 E89-M1: plan — intrinsic sizing, vertical-align, presentational hints`.
- **Epic 1–88 완료.** Epic 86(HTTPS·쿠키·리다이렉트), 87(테두리 변별, 시스템 글꼴
  대체, UA 기본 스타일), 88(한중일 줄바꿈, 인라인 배경, 합성 기울임, 블록 대체 요소)이
  최근 작업입니다.
- **Epic 89 진행 중, M1만 완료.** M2–M6은 병렬 에이전트로 시작했다가 사용자 지시로
  중단했습니다(커밋 없음). M7(통합)은 미착수입니다. 미완성 변경 두 개를 패치로
  보존했습니다(§4.4).
- Epic 89 직전에 별도 커밋으로 고친 것:
  - `260e54d`: `@media (min-width: 30em)`의 em/rem 단위.
  - `f92b4aa`: `overflow` 클립 합성을 클립 영역으로 한정. Hacker News 프레임당
    553 → 39 ms.

## 1. 프로젝트와 빌드

Rust로 새로 만든 브라우저 엔진입니다. 파이프라인은
HTML/CSS 파싱 → 스타일 → 레이아웃 → tiny-skia 페인트 → PNG/창이고, JS는 Boa입니다.

| Crate | 역할 |
|-------|------|
| `dom`, `html`, `css` | DOM, HTML 파서, CSS 파서 |
| `style` | cascade·계산값 (`computed.rs`, `properties.rs`, `cascade.rs`, `ua.rs`) |
| `layout` | 박스 트리(`boxtree.rs`), 블록(`block.rs`), 인라인(`inline.rs`), flex/grid/table, `intrinsic.rs`(E89) |
| `paint` | 디스플레이 리스트(`display.rs`), 래스터(`raster.rs`), 글꼴(`font.rs`) |
| `net` | file/data/http(s) 로더 (ureq 3 + rustls, 쿠키) |
| `js` | Boa 기반 DOM 바인딩 |
| `cli` | `starfish` 바이너리 |

툴체인은 rustc/cargo 1.95.0입니다.

```sh
cargo test --workspace                       # 전체 테스트 (약 2,300개)
cargo build                                  # ⚠ cargo test는 target/debug/starfish를 다시 빌드하지 않는다
./target/debug/starfish render <파일|URL> -o out.png [--width 800]
timeout 5 ./target/debug/starfish open <페이지>; echo $?   # 창 모드 스모크 테스트: 124면 정상
cargo build --release
./target/release/starfish bench <페이지> --frames 20        # load / first render / render / interact (ms)
```

### 검증 루틴 (모든 변경)

1. `cargo test --workspace`가 전부 통과.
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
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Signed-off-by: MuHong Byun <mh.byun@samsung.com>
  ```
- **수정하면 항상 커밋하고 `main`에 푸쉬합니다.** 푸쉬는 이 본체 저장소에만 합니다.
  서브모듈은 푸쉬하지 않고, 서브모듈 포인터 변경도 커밋하지 않습니다.
- 최소 변경 원칙:
  - 요청 범위 밖은 고치지 않고 보고만 합니다.
  - 알려진 한계를 남길 때는 `// shortcut: <한계>, <언제 고칠지>` 주석을 답니다.
  - 마일스톤 코드에는 `// E89-M2: …`처럼 에픽 번호 주석을 다는 것이 관례입니다.
  - 답변 끝에 "생략한 것과 위험"을 한두 줄로 적습니다.
- **포맷:** 저장소 전체가 rustfmt-clean이 아닙니다.
  - `cargo fmt`를 전체에 돌리면 수백 군데가 바뀌므로 **금지**입니다.
  - `cargo fmt --check` 출력 중 자기가 바꾼 hunk만 손으로 맞춥니다.
- **UA 스타일시트(`style/src/ua.rs`)에 의사 클래스를 쓰지 않습니다.** 쓰면 cascade
  캐시가 꺼져 다음 테스트 3개가 깨집니다: `cascade_cache_shares_identical_list_items`,
  `cascade_cache_keys_on_disabled_state`, `is_plain_keeps_cache_on`.
  - 예: `a:any-link` 대신 `a[href]`.
- 외부 사이트에서 받은 HTML/CSS는 저장소에 커밋하지 않습니다. 재현은 §4.5처럼
  내려받아 로컬에서만 합니다.
- 사용자 정보(이메일 등)를 외부 요청에 넣지 않습니다.

## 3. 에픽 진행 방식

사용자의 기본 지시는 "다음 에픽을 계속 진행하고, 에픽은 하위 에이전트들이 **병렬로**
구현할 수 있게 계획하라"였습니다. 2026-12-04에 "작업을 멈추라"는 지시로 중단됐습니다.
다시 진행할지는 사용자 지시를 따르십시오.

1. **M1 = 계획 + 공용 인터페이스** (직접 작성).
   - `docs/ROADMAP-epicNN.md`: 배경, 인터페이스, 마일스톤 표
     (Scope / Files / Done-when / Status ⬜✅), 비목표.
   - 병렬 작업이 서로 막히지 않도록 공용 타입·함수를 먼저 넣고 커밋·푸쉬합니다.
2. **M2…Mn = 병렬 구현.** 서로 **다른 파일**을 맡는 worktree 에이전트로 나눕니다.
   - 사용 도구: `Agent`, `isolation: "worktree"`, `run_in_background`.
   - 각 에이전트에게 지시할 내용:
     - 자기 파일만 수정합니다.
     - 테스트는 자기 파일 끝의 `#[cfg(test)] mod e89_tests`에 넣습니다.
       (`layout/src/lib.rs`에 넣으면 머지 충돌이 납니다.)
     - 검증 루틴(§1)을 돌립니다.
     - 커밋은 한 번만 하고 푸쉬하지 않습니다. 같은 커밋에서 자기 로드맵 칸을 ✅로 바꿉니다.
     - 보고서에 커밋 해시, 바꾼 것, 남긴 한계, 통합자가 알아야 할 것을 적습니다.
3. **체리픽.** 작업 트리가 더러우면 stash로 잠시 치웁니다(공유 stash이므로 고유 메시지로
   push하고, 그 SHA로 apply).
   ```sh
   # pick.sh <commit> <roadmap-file> <milestone-id>: 로드맵 표 충돌은 자동 해결
   git cherry-pick "$1" >/dev/null 2>&1
   if git status --short | grep -q "^UU $2"; then
     git checkout --ours "$2" && sed -i "s/^\(| \*\*$3\*\*.*\)⬜ |\$/\1✅ |/" "$2" && git add "$2" && git -c core.editor=true cherry-pick --continue >/dev/null
   fi
   ```
   이후 worktree를 정리합니다:
   `git worktree remove --force .claude/worktrees/agent-<id> && git branch -D worktree-agent-<id>`.
4. **마지막 M = 통합** (직접 수행).
   - 전체 테스트를 돌립니다.
   - `cargo build` 후 골든 PNG를 비교합니다.
   - 예제 `docs/examples/eNN.html`을 렌더해서 봅니다.
   - 창 스모크 테스트를 합니다.
   - 릴리스 bench 결과로 `docs/BENCH.md`를 갱신합니다.
   - 로드맵에 "Found and fixed during Mn"을 기록합니다.
   - 커밋하고 푸쉬합니다.
5. 사용자는 agy 사용을 원했습니다. Flowmux 워크스페이스가 `inline` 모드라 작업자를
   띄울 수 없으므로, 네이티브 하위 에이전트를 쓰고 그 사실을 보고했습니다.
   - 매 작업 전 `python3 ~/.claude/skills/flowmux-team/scripts/team.py context`로 모드를
     확인합니다.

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
- 이 방법으로 E88-M4의 회귀(0.77 → 0.93 ms)를 찾았습니다.

## 4. Epic 89 — 남은 일

계획 전문은 `docs/ROADMAP-epic89.md`에 있습니다. 배경은 실제 사이트(Hacker News,
rust-lang.org)에서 드러난 네 가지 문제입니다.

1. **shrink-to-fit이 없습니다.** 다음이 모두 가용 폭 전체를 차지합니다.
   - 플로트, inline-block, 절대 위치 상자
   - `flex-basis: auto`인 flex 항목
   - 블록만 담은 표 칸
   - HN에서는 투표 화살표 칸(`<td><center><a><div style=width:10px>`)이 표를 먹어
     **기사 제목이 전부 화면 밖으로** 밀립니다. grid만 자체 측정이 있습니다.
2. **flex/grid 항목이 블록화되지 않습니다.** 인라인 자식(`<a>`, `<span>`)들이 익명 항목
   **하나**로 합쳐집니다.
3. **`vertical-align`이 전혀 없습니다.** 표 칸도 항상 위 정렬입니다.
4. **HTML 표현 속성을 무시합니다** (`bgcolor`, `align`, `valign`, `width`, `<font>` 등).
   HN의 주황 막대와 베이지 배경이 사라집니다.

### 4.1 M1에서 들어간 인터페이스 (`11c2099`)

- `crates/layout/src/intrinsic.rs`
  - `content_widths(b, styled, doc, m, images, cache) -> ContentWidths { min, max }`
    - **content box** 폭을 돌려줍니다. padding·border·margin은 호출자가 더합니다.
    - 상자를 새 containing block 위에서 폭 100 000과 0으로 두 번 배치합니다.
    - 그 결과를 정렬과 무관하게 읽습니다:
      - 줄은 조각들의 span(오른쪽 끝 − 왼쪽 끝)으로 셉니다.
      - 블록 자식은 재귀로 내용 폭을 구하고, padding·border와 px margin(auto·%는 0)을 더합니다.
      - 고정 px 폭, 표, 대체 요소, 원자 인라인은 배치된 폭을 그대로 씁니다.
      - row flex 컨테이너는 항목 합 + 간격입니다. 단, min-content에서 wrap이면 최댓값입니다.
      - 절대·고정 위치 자식과 바깥 marker는 제외합니다.
    - 요소별로 `MeasureKind::{MaxContent, MinContent}` 캐시에 저장됩니다(레이아웃 1회 범위).
    - **호출 후 상자는 탐침 폭으로 배치된 상태**이므로, 실제 폭으로 다시 배치해야 합니다.
    - 폭이 고정된 상자에는 부르지 마십시오.
  - `ContentWidths::fit(avail)` = `min(max(min, avail), max)` (CSS 2.1 §10.3.5).
  - 알려진 한계 (`shortcut:` 주석):
    - grid 컨테이너는 행 합이 아니라 가장 넓은 항목으로 셉니다.
    - 100 000px보다 긴 줄은 잘립니다.
    - `text-indent`는 무시합니다.
    - `text-align: justify`가 강제 줄바꿈 줄을 늘린다면 max가 부풀 수 있습니다(미확인).
  - 테스트 5개: `intrinsic::tests`.
- `starfish_style::VerticalAlign` + `ComputedStyle.vertical_align`
  - 상속되지 않으며 `inherit`/`initial`을 지원합니다.
  - 퍼센트는 자기 `line-height` 기준입니다.
  - UA 규칙: `sub`/`sup` → `sub`/`super`, `thead, tbody, tfoot, tr` → `middle`, `td, th` → `inherit`.
  - 아직 레이아웃이 쓰지 않으므로 렌더 결과는 변화가 없습니다.
- `#[allow(dead_code)]`가 `layout/src/lib.rs`의 `mod intrinsic`과
  `cache.rs`의 `MeasureKind`에 붙어 있습니다. **M7에서 제거합니다.**

### 4.2 남은 마일스톤과 착수 지점 (줄 번호는 `11c2099` 기준)

| M | 파일(소유) | 시작할 곳 |
|---|-----------|-----------|
| M2 shrink-to-fit | `layout/src/block.rs`, `float.rs` | `place_float`(650): 지금은 containing 폭으로 배치합니다. 절대 위치 폭 계산(891 `_ => cbw`). `layout_inline_block`(252)의 ruby 특수 처리 `ruby_shrink_width`(300)는 일반 규칙이 대체하면 제거합니다. % margin·padding은 실제 containing block 기준으로 다시 계산해야 합니다. |
| M3 flex | `layout/src/flex.rs`, `boxtree.rs`의 `flexify_children`만 | `flexify_children`(906)은 flex와 grid가 공유합니다(호출 450). 인라인 런 전체를 익명 블록 하나로 감싸는데, 요소마다 항목이 되고 텍스트 런만 감싸야 합니다. `flex_base_main`(346)은 auto basis 항목을 컨테이너 폭으로 배치해 그 폭을 basis로 쓰는데, 이게 버그입니다. 축소 단계 `resolve_flex_line`(445)에 자동 최소 크기(min-content)를 넣습니다. 블록화된 `<a>`의 computed `display`는 여전히 `inline`이므로 `layout_block` 경로를 확인하십시오. |
| M4 table | `layout/src/table.rs` | `measure_cell_width`(807)와 `max_content_right`(983)를 쓰고, 잎이 없으면 칸 전체 폭으로 폴백하는 부분을 `content_widths`로 대체합니다. 열 폭 계산("Auto table: shrink-to-fit", 653)을 열별 min/max 방식으로 바꿉니다. `size_rows`(879) 이후 칸 내용의 세로 정렬(top/middle/bottom)을 넣습니다. ⚠ 이제 td 기본값이 `middle`이므로 위 정렬을 가정한 기존 테스트의 기대값이 바뀔 수 있습니다. 바꿀 때는 이유를 커밋에 적습니다. `width` 속성 폴백(717)은 남겨 두고, M7에서 M5 힌트와 겹치면 정리합니다. |
| M5 hints | `style/src/cascade.rs`, 새 `hints.rs`, `lib.rs` 테스트 | inline `style=""` 처리(`cascade.rs` 568)처럼, 명시도 0인 Author 선언을 **모든 author 규칙보다 앞에** 넣습니다. cascade 캐시가 속성이 다른 요소끼리 스타일을 공유하지 않게 해야 합니다. 미완성 패치가 있습니다(§4.4). |
| M6 vertical-align | `layout/src/inline.rs` | 줄 상자 조립부에서 조각 y, baseline, ascent/descent, line-height를 계산하는 곳을 찾습니다. 인라인 조상들의 이동값은 누적됩니다. `top`/`bottom`은 나머지를 배치한 뒤 정렬합니다. 줄 높이는 정렬된 상자를 다 담도록 늘립니다. baseline만 있는 줄은 지금과 바이트 동일해야 합니다. E88-M3 인라인 장식(가장자리 항목)도 함께 움직여야 합니다. |
| M7 통합 | `cli`, docs | §3의 통합 절차 + HN·rust-lang 전후 비교 + `docs/examples/e89.html`(이미 커밋됨, 아직 렌더 검증 전) + `dead_code` allow 제거 + `docs/BENCH.md` 갱신. |

M2, M3, M4는 서로의 결과에 기대는 부분이 있습니다. 예를 들어 표 칸 안 inline-block은
M2가 있어야 줄어듭니다. 각자 테스트는 독립적으로 통과해야 하고, 최종 확인은 M7에서 합니다.

### 4.3 데모 PNG 영향

`docs/examples/demo.html`은 플로트, inline-block, flex, 표, 절대 위치, vertical-align을
쓰지 않습니다. 그래서 모든 마일스톤에서 데모 PNG **바이트 동일**을 완료 조건으로 유지할 수
있습니다.

### 4.4 미완성 작업 (커밋 안 됨, 패치로 보존)

| 패치 | 내용 | 상태 |
|------|------|------|
| `docs/handoff/e89-m2-wip.patch` | M2: `block.rs`에 `layout_block_at_width(…, fit: Option<f32>, …)`와 `shrink_to_fit(...)` 도입, `calculate_block_width`에 `fit` 인자 추가, inline-block·플로트·절대 위치에 적용, ruby 특수 처리 제거 | **컴파일 안 됨.** `content_widths` import가 빠져 있고 편집 도중에 끊겼습니다. `place_float`와 `layout_abs_box`에도 `shrink_to_fit` 호출이 들어가 있지만 테스트는 없습니다. 참고만 하고 처음부터 다시 해도 됩니다. |
| `docs/handoff/e89-m5-wip.patch` | M5: `style/src/hints.rs`(202줄: `hint_css`, legacy colour, dimension, `<font size>`, table border/cellpadding/cellspacing), `cascade.rs`에서 힌트를 Author·명시도 0·최하위 layer·최초 source order로 삽입(캐시 밖에서 요소별로 생성), `lib.rs`에 `e89_tests` | style 테스트 **648/649 통과**. 실패는 자체 테스트 `hn_presentational_hints`의 `<font size=+1>` → 기대 18px, 실제 16px입니다. 원인: `font-size` **longhand가 `large` 등 키워드를 받지 않고**, `font` 단축 속성(`properties.rs` 약 5091)만 받습니다. 해결책은 둘 중 하나입니다: `font_size_of`(5022)에 키워드 추가, 또는 힌트가 px(10/13/16/18/24/32/48)를 내보내기. 캐시 정합성, HN 렌더, 성능은 미검증입니다. |

적용: `git apply docs/handoff/e89-m5-wip.patch` (`11c2099`에서 깨끗하게 적용됨을 확인).

이 PC에는 원래 worktree도 남아 있습니다(변경 동일, 커밋 없음):

- `.claude/worktrees/agent-abf8edf73c1a253ba` (M2)
- `.claude/worktrees/agent-a87edbaa876a5868b` (M5)

다 쓰면 `git worktree remove --force <경로> && git branch -D worktree-agent-<id>`로 지웁니다.

### 4.5 재현 자료

**실사이트 로컬 사본 만들기** (커밋 금지, 작업 폴더에서):

```sh
mkdir -p hn && cd hn
curl -s https://news.ycombinator.com -o hn.html
curl -s https://news.ycombinator.com/news.css -o news.css
python3 -c "import re;s=open('hn.html').read();open('local.html','w').write(re.sub(r'href=\"news.css[^\"]*\"','href=\"news.css\"',s))"
cd .. && mkdir -p rl && cd rl
curl -sL https://www.rust-lang.org -o index.html
for f in $(grep -o '/static/styles/[^"]*\.css' index.html); do curl -sL "https://www.rust-lang.org$f" -o "$(basename $f)"; done
python3 -c "import re;s=open('index.html').read();s=re.sub(r'href=\"/static/styles/([^\"]+)\"',r'href=\"\1\"',s);s=s.replace('src=\"/static/images/','src=\"https://www.rust-lang.org/static/images/');open('local.html','w').write(s)"
```

**축소 재현:**

```html
<!-- shrink-to-fit 종합 (--width 500): 모든 색 상자가 글자 폭이어야 함 -->
<div style="overflow:hidden"><div style="float:left;background:#fcc">float A</div><div style="float:left;background:#cfc">float B</div></div>
<div><span style="display:inline-block;background:#ccf"><div>ib block</div></span> after</div>
<div style="position:relative;height:30px"><div style="position:absolute;left:0;top:0;background:#ffc">abs box</div><div style="position:absolute;right:0;top:0;background:#cff">abs right</div></div>
<div style="display:flex;flex-wrap:wrap;gap:8px"><div style="background:#fcf">flex 1</div><div style="background:#cfc">flex 2</div><div style="background:#ccf">flex 3</div></div>
<div style="display:flex;justify-content:space-between"><div style="background:#fcf">left</div><div style="background:#cfc">right</div></div>
<table border=1><tr><td><div style="width:20px;height:10px;background:#999"></div></td><td>title</td></tr></table>

<!-- HN 기사 행 구조: 제목 열이 보여야 함 -->
<table border="0" cellpadding="0" cellspacing="0" width="400">
<tr class="athing"><td align="right" valign="top" class="title"><span class="rank">1.</span></td><td valign="top"><center><a href="#"><div style="width:10px;height:10px;background:#999"></div></a></center></td><td class="title"><span class="titleline"><a href="#">Story title here</a></span></td></tr>
<tr><td colspan="2"></td><td class="subtext">53 points by someone</td></tr>
</table>

<!-- flex 블록화: 두 항목이어야 함 -->
<nav style="display:flex;justify-content:space-between"><a href="#">A</a> <a href="#">B</a></nav>
```

**참고 수치** (릴리스, 부하 낮을 때):

| 페이지 | 프레임당 렌더 |
|--------|---------------|
| `demo.html` | 0.4 ms |
| `e82.html` | 5.4 ms |
| `e88.html` | 1.2 ms (첫 렌더 92 ms) |
| HN 로컬 사본 | 39 ms (`f92b4aa` 이후) |
| rust-lang 로컬 사본 | 47 ms (첫 렌더 약 5.9 s, 원격 이미지를 순차로 받기 때문) |

## 5. Epic 89 이후 백로그 (조사된 것)

- **페인트:** 클립·opacity·transform·clip-path 레이어가 여전히 **페이지 전체 크기
  픽스맵**을 할당합니다. 합성은 `f92b4aa`에서 클립 영역으로 줄였지만 할당 비용이 남아,
  `overflow:hidden` div 60개가 프레임당 약 100 ms입니다. 레이어를 경계 크기로 할당하거나,
  내용이 넘치지 않는 클립을 생략하는 방안이 있습니다.
- **네트워크:** 하위 리소스(이미지·CSS·JS)를 순차로 받습니다. HN 원격 렌더 2.1 s vs 로컬 0.7 s.
- **`font-size` longhand 키워드**(`small`, `large`, …)가 지원되지 않습니다. M5에 영향이 있습니다(§4.4).
- Wikipedia 레이아웃 겹침. Epic 89 이후 다시 확인해야 합니다.
- 페이지마다 `FontDb`를 새로 만듭니다(시스템 글꼴 스캔이 반복됨).
- 인라인 장식의 한계:
  - 가장자리가 별도 줄 항목이어서, 그 앞 공백에서 줄이 끊길 수 있습니다.
  - 가장자리가 있는 줄에는 bidi/justify가 적용되지 않습니다.
- 그 밖의 렌더링 결함:
  - 한중일 문자만 있는 양쪽 정렬 줄이 한 글자 정도 모자랍니다.
  - canvas 기울임체에 shear가 적용되지 않습니다.
  - `pre-line`이 인라인 요소를 가로질러 공백을 잘라냅니다.
- 기능 후보: 텍스트 선택/클립보드, `<select>` 드롭다운 UI, 기록 항목별 스크롤 복원,
  증분 레이아웃.

## 6. 이 PC에만 있는 것

- 작업 메모리: `~/.claude/projects/-home-bwikbs-workspace-work-lwe-work2-starfish-rs/memory/`.
  "에픽 계속 진행, 병렬 계획" 피드백과 "Epic 89 중단" 메모가 있습니다.
- 임시 작업 폴더(`/tmp/claude-1000/...`)에 있는 것들은 재부팅하면 사라질 수 있습니다.
  - HN·rust-lang 사본, 축소 재현 파일
  - 비교용 렌더(`before-hn.png`, `before-rl.png`, `before-stf.png`)
  - 위 `pick.sh`
- §4.4의 worktree 두 개.
