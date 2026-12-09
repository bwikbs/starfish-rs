# 인수인계 — starfish-rs (2026-12-09 기준)

이 문서는 이 저장소 작업을 이어받는 에이전트를 위한 것입니다. 맨 위부터 읽으면
"지금 어디까지 했고, 다음에 무엇을 어떻게 하며, 무엇을 지켜야 하는지"를 알 수
있게 정리했습니다. 최근 완료된 에픽의 계획과 통합 기록은 `docs/ROADMAP-epic91.md`에
있습니다.

## 0. 현재 상태 요약

- 저장소: `git@github.com:bwikbs/starfish-rs.git`, 브랜치 `main` (`origin/main`과 같음).
- 마지막 기능 커밋: 이 문서를 갱신한 `E91-M7: integration — …` 커밋.
- **Epic 1–91 완료.** 최근 작업:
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
- 현재 진행 중인 에픽은 없으며, worktree와 WIP 패치도 모두 정리되었습니다.
  다음 작업은 사용자 지시에 따라 **Epic 92**를 계획하거나 §5 백로그에서 선정합니다.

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
| `js` | Boa 기반 DOM 바인딩 |
| `cli` | `starfish` 바이너리 |

툴체인은 rustc/cargo 1.95.0입니다.

```sh
cargo test --workspace                       # 전체 테스트 (2,367개)
cargo build                                  # ⚠ cargo test는 target/debug/starfish를 다시 빌드하지 않는다
./target/debug/starfish render <파일|URL> -o out.png [--width 800]
timeout 5 ./target/debug/starfish open <페이지>; echo $?   # 창 모드 스모크 테스트: 124면 정상
cargo build --release
./target/release/starfish bench <페이지> --frames 20        # load / first render / render / interact (ms)
```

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
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Signed-off-by: MuHong Byun <mh.byun@samsung.com>
  ```
- **수정하면 항상 커밋하고 `main`에 푸쉬합니다.** 푸쉬는 이 본체 저장소에만 합니다.
  서브모듈은 푸쉬하지 않고, 서브모듈 포인터 변경도 커밋하지 않습니다.
- 최소 변경 원칙:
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
   - 병렬 작업이 서로 막히지 않도록 공용 타입·함수를 먼저 넣고 커밋·푸쉬합니다.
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
   - 커밋하고 푸쉬합니다.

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

## 4. Epic 91 완료 요약

상세 내용은 `docs/ROADMAP-epic91.md`에 있습니다. (Epic 90은 `docs/ROADMAP-epic90.md`.)

### 4.1 커밋 내역 (`970222a` → M7)

| 커밋 | 마일스톤 | 요약 |
|------|---------|------|
| `970222a` | E91-M1 | 계획 |
| `c5d126a` | E91-M2 | flex 항목을 사용 크기로 배치(`block.rs` `layout_block_at_used_width`), 퍼센트 높이 flex 컨테이너·늘어난 항목의 확정 높이(`flex.rs` `definite_height`) |
| `d1fb734` | E91-M3 | 인라인 상자 안의 abs/float 자식을 줄 위 0크기 항목(`oof_on_line`)으로 유지해 정적 위치·float 배치, `<li><a><div>` 마커(`inline.rs`, `boxtree.rs`) |
| `53543ef` | E91-M4 | 규칙 인덱스(`style/src/rule_index.rs`): 오른쪽 compound의 id/class/tag 버킷 + 조상 특징 필터, 결과 바이트 동일 |
| `a94f5ba` | E91-M5 | `document.compatMode`, doctype `publicId`/`systemId`, 문서 모드로 fragment 파싱(`parse_in_mode`), 스크립트 쪽 URL은 `<base href>` 기준 |
| `80cebe0` | E91-M6 | viewBox 없는 SVG 이미지에 `viewBox="0 0 w h"` 합성(`image_store.rs`), 대체 요소 상자에 `role()` 적용(`display.rs`) |
| M7 | E91-M7 | 통합: 아래 §4.2, `docs/examples/e91.html`, `BENCH.md` |

### 4.2 통합(M7)에서 발견해 수정한 것

- **스크립트 prefetch가 `<base href>`를 무시** (`paint/src/lib.rs` `subresource_urls`): M5 이후 js 크레이트는
  base 기준으로 스크립트를 받으므로, prefetch도 base 기준으로 바꿨습니다(아니면 같은 스크립트를 두 번 받음).
- **`data:image/svg+xml` 이미지가 로드되지 않음** (`image_store.rs` `is_svg_url`): 경로가 `.svg`로 끝날 때만 SVG로
  취급해 data URL SVG가 래스터 디코더에서 실패했습니다. 이제 SVG로 파싱합니다(확장자 없는 http(s) SVG는 아직 아님).
- M2가 column flex 항목의 가로 padding을 두 번 빼던 것도 고쳐 `e90.html` 렌더가 바뀌었습니다(의도된 변경).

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

**참고 수치** (Epic 91 이후 릴리스, width 800, 전체 표는 `docs/BENCH.md`):

| 페이지 | 프레임당 렌더 (median) |
|--------|------------------------|
| `docs/examples/demo.html` | 0.4 ms |
| `docs/examples/e82.html` | 2.9–3.6 ms (부하에 따라) |
| `docs/examples/e91.html` | 0.8 ms (첫 렌더 41 ms) |
| HN 로컬 사본 (800×1469) | 22 ms |
| rust-lang.org 로컬 사본 | 26 ms |
| Wikipedia 로컬 사본 (800×8763) | 381 ms (이전 800 ms, 페인트가 약 70%) |
| `overflow:hidden` div 60개 | 3.8 ms (이전 100 ms) |
| HN 원격 `render` 벽시계 | 1.45 s (이전 1.62 s, 문서 자체가 약 0.7 s) |

## 5. Epic 92+ 백로그 (조사된 것)

- **레이아웃 (우선순위 높음):**
  - **블록의 퍼센트 `height`가 전혀 풀리지 않습니다.** `calculate_block_height`(`block.rs`)가 모든 퍼센트를 `auto`로 취급해
    `<div style="height:300px"><div style="height:100%">`도 내용 높이입니다. 확정 높이를 containing block으로 내려보내야
    합니다(루트/뷰포트 `html,body{height:100%}` 포함). E91-M2의 `flex.rs` `definite_height`는 flex 컨테이너만 위한 임시 경로입니다.
  - **대체 요소(`<img>` 등)의 `border`/`padding`/`background`가 그려지지 않고 레이아웃 공간도 차지하지 않습니다.**
  - 인라인 상자 안 float는 단락 맨 위에 놓입니다(줄 위치 아님); `<li><div>`(분할 없이 블록으로 시작)는 마커 없음;
    abs 상자는 줄에 실린 경우만 정적 위치를 가짐; 인라인 안 float는 고유 폭 계산에서 빠짐(E91-M3 shortcut).
  - 블록-인-인라인: 빈 조각을 버려 블록만 감싼 장식 인라인은 가장자리가 없고, `<a><div>` 안 텍스트에 밑줄이 전파되지 않습니다.
  - flex: 높이가 정해진 세로 컨테이너엔 자동 최소 높이 없음; 세로 `flex-wrap` + `max-height` 줄바꿈 없음.
  - 대체 요소: 높이가 정해진 부모 안의 퍼센트 `height`도 auto로 취급(`inline.rs` shortcut); `calc()` 퍼센트 높이는
    여전히 폭 기준; `list-style-image`와 같은 src의 `<img>`는 marker로 오인되어 in-flow(`display.rs` `role()` shortcut).
  - `flex.rs` / `table.rs`의 로컬 `clone()` 우회(E89-M3/M4)는 지연 클론 프로브 이후 중복이므로 정리할 수 있습니다.
- **성능:** Wikipedia 프레임(381 ms)의 약 70%가 페인트(tiny-skia 블릿)입니다 — 화면 밖 명령 컬링, 타일/레이어 재사용 후보.
  스타일 규칙 인덱스는 `style_tree` 호출마다 다시 만듭니다(시트와 함께 캐시 가능). `:hover` 한 번에 전체 재스타일.
- **HTML / DOM:** `p_in_scope`가 button scope의 표 경계만 봄; fragment는 항상 body 문맥으로 파싱; `img.src`/`a.href`
  getter가 절대 URL이 아닌 속성 원문을 돌려줌; 스크립트가 나중에 넣은 `<base>` 무시.
- **네트워크:** prefetch 뒤 하위 리소스 오류가 `LoadError::Network`로 납작해짐.
- **페인트:** `mix-blend-mode`·`mask-image` 레이어는 여전히 전체 페이지를 필터·합성; SVG mask 내용은 전체 크기 스크래치에
  그림; SVG 배경 타일은 `background-blend-mode`를 무시하고 타일마다 다시 생성; viewBox 합성은 px `width`·`height`가
  둘 다 있을 때만; `.svg` 경로가 아닌 http(s) SVG 이미지는 래스터로 디코드하려다 실패(`Content-Type` 판별 필요).
- **스타일 / 힌트:** `hints.rs`가 힌트 있는 요소마다 작은 스타일시트를 파싱합니다.
- **인라인 장식의 한계:** 가장자리가 별도 줄 항목이라 그 앞 공백에서 줄이 끊길 수 있고, 가장자리가 있는 줄에는
  bidi/justify가 적용되지 않습니다.
- **그 밖의 렌더링 결함:** 한중일 문자만 있는 양쪽 정렬 줄이 한 글자 정도 모자람; canvas 기울임체에 shear 없음;
  `pre-line`이 인라인 요소를 가로질러 공백을 잘라냄.
- **기능 후보:** 텍스트 선택/클립보드, `<select>` 드롭다운 UI, 기록 항목별 스크롤 복원, 증분 레이아웃.

## 6. 이 PC에만 있는 것

- 작업 메모리: `~/.claude/projects/-home-bwikbs-workspace-work-lwe-work2-starfish-rs/memory/`.
- 임시 작업 폴더(`/tmp/claude-1000/s/516009643522/scratchpad/`)는 재부팅하면 사라질 수 있습니다.
  - `hn/`, `rl/`, `wk/`: 실사이트 로컬 사본(HN에는 `triangle.svg` 포함)
  - `e91before/`: Epic 91 이전 릴리스 바이너리(`starfish`)·예제/실사이트 렌더(`ex/`), `e91after/`: 이후
  - `e91/`: 재현 페이지, `pmp.sh`(gdb 샘플링 프로파일러)
  - `demo.png`: `demo.html` 골든 PNG, `ovf2.html`: clip 60개 성능 페이지, `pick.sh`: 체리픽 스크립트
