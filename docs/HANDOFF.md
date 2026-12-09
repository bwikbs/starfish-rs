# 인수인계 — starfish-rs (2026-12-09 기준)

이 문서는 이 저장소 작업을 이어받는 에이전트를 위한 것입니다. 맨 위부터 읽으면
"지금 어디까지 했고, 다음에 무엇을 어떻게 하며, 무엇을 지켜야 하는지"를 알 수
있게 정리했습니다. 최근 완료된 에픽의 계획과 통합 기록은 `docs/ROADMAP-epic92.md`에
있습니다.

## 0. 현재 상태 요약

- 저장소: `git@github.com:bwikbs/starfish-rs.git`, 브랜치 `main` (`origin/main`과 같음).
- 마지막 기능 커밋: 이 문서를 갱신한 `E94-M7: integration — …` 커밋.
- **Epic 1–94 완료.** 최근 작업:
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
- 현재 진행 중인 에픽은 없으며, worktree와 WIP 패치도 모두 정리되었습니다.
  다음 작업은 사용자 지시에 따라 **Epic 95**를 계획하거나 §5 백로그에서 선정합니다.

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
cargo test --workspace                       # 전체 테스트 (2,390개)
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

## 4. Epic 94 완료 요약

상세 내용은 `docs/ROADMAP-epic94.md`에 있습니다. (Epic 93은 `docs/ROADMAP-epic93.md`.)

### 4.1 커밋 내역 (`8c1dfcb` → M7)

| 커밋 | 마일스톤 | 요약 |
|------|---------|------|
| `8c1dfcb` | E94-M1 | 계획 |
| `ea5c6b5` | E94-M3 | `raster.rs` `clip_out_border_box`: 바깥 그림자 마스크에서 border box가 완전히 덮는 픽셀을 지움(불투명 박스는 바이트 동일) |
| `8131a54` | E94-M6 | 세로 flex 항목의 flex된 높이를 자식 `cb_height`로, `position:fixed`는 뷰포트 높이 기준(`lib.rs`), 표 명시 높이를 auto 행에 비례 분배, grid는 자기 크기가 있는 축에서 stretch 안 함 |
| `4862c58` | E94-M2 | `LayoutBox::deco_trail`(같은 장식 상자의 다음 단어까지 간격)로 밑줄 연장, `text_decoration_propagated`가 `DecorationPaint`(선·색·스타일·두께) |
| `6f15df1` | E94-M4 | `rasterize_indexed_glyph`가 `Rc<GlyphBitmap>` 캐시(16 MiB, 넘치면 전부 비움), `resolve_id` 메모, shape 조회 무할당 |
| `ea7a90b` | E94-M5 | `Page::from_styles`(전환 시작 스타일, 폭별 보관·`sync`에서 비움), `:has()` 메모(`AncestorMemo`), UA 시트 스레드당 한 번 파싱, `inherit` 복사 줄임 |
| M7 | E94-M7 | 통합: 아래 §4.2, `docs/examples/e94.html`, `BENCH.md` |

### 4.2 통합(M7)에서 발견해 수정한 것

- **shape 캐시가 무한히 커짐** (`font.rs`): `Page`가 `FontDb`를 프레임 사이에 유지하므로 창을 오래 열면 모양 잡은 모든
  텍스트가 쌓였습니다. 50 000개에서 전부 비우도록 상한을 둠(`e94_tests::shape_cache_is_bounded`).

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

**참고 수치** (Epic 94 이후 릴리스, width 800, 전체 표는 `docs/BENCH.md`):

| 페이지 | 프레임당 렌더 (median) |
|--------|------------------------|
| `docs/examples/demo.html` | 0.4 ms |
| `docs/examples/e82.html` | 2.5 ms |
| `docs/examples/e92.html` | 1.3 ms (첫 렌더 53 ms) |
| HN 로컬 사본 (800×1469) | 16 ms, hover 1.6 ms |
| rust-lang.org 로컬 사본 | 20 ms, hover 0.9 ms |
| Wikipedia 로컬 사본 (800×8925) | 50 ms, hover 41 ms (스타일 재계산 + 트리 전체 비교) |
| blend 상자 50개 / blur 그림자 상자 50개 | 10 ms / 18 ms (이전 158 ms / 1.1 s) |
| `overflow:hidden` div 60개 | 3.8 ms (이전 100 ms) |
| HN 원격 `render` 벽시계 | 1.45 s (이전 1.62 s, 문서 자체가 약 0.7 s) |

## 5. Epic 95+ 백로그 (조사된 것)

- **성능 (다음 목표):** Wikipedia hover(41 ms)의 약 절반이 새 `StyledTree`와 보관된 프레임의 트리를 통째로 비교하는 데
  들어갑니다(`Page::render_changed`, `ComputedStyle::eq`와 내부 HashMap 해싱). 나머지는 전체 재스타일 — 영향받는 하위
  트리만 다시 계산하는 부분 재스타일(무효화 집합)과 값싼 변경 감지가 다음 단계. 렌더(50 ms)에서는 선택자 매칭
  (`RuleIndex::matches` 약 20 %, 호출당 후보 약 30만 번), 요소마다 5개 의사 요소 검사, 이전 프레임 `ComputedStyle` 해제,
  `font_family: Vec<String>` 복제가 남았습니다. 규칙 인덱스는 여전히 호출마다 재구성(비용 < 0.5 %, 정확한 키 필요).
- **페인트:**
  - `box-shadow: inset`이 바깥 그림자로 처리됨(파서가 `inset` 무시); 그림자 여러 개(쉼표) 미지원.
  - 둥근/소수 좌표 border box의 AA 가장자리 픽셀에는 바깥 그림자가 남음(E94-M3 shortcut).
  - 물결·점선 장식이 단어마다 무늬를 새로 시작; 전파 장식은 값 한 벌만(겹친 장식 상자); `<u>a </u>b`의 공백은 안 이어짐.
  - 퍼센트 `border-radius`가 원형으로만(타원 모서리가 그리기 전체에 없음 — 명령마다 반지름 하나).
  - SVG mask 내용은 전체 크기 스크래치에 그림; SVG 배경 타일은 `background-blend-mode` 무시·타일마다 재생성;
    `space`/`round`와 다른 키워드의 쌍(`space no-repeat`), `mask-repeat`의 `space/round` 미지원.
  - 글리프 캐시·shape 캐시는 상한에서 전부 비움(LRU 아님).
- **레이아웃:**
  - 퍼센트 높이의 남은 경우: 중첩 flex 컨테이너는 flex된/늘어난 크기를 자기 높이로 쓰지 않음; 여러 줄 flex·높이가 auto인
    컨테이너의 stretch 항목은 불확정(§9.4 11단계 재배치 없음); 위치 지정 조상 없는 abs는 문서 높이 기준; grid는 `normal`과
    `stretch`를 구분 못 해 이미지도 늘어남·stretch가 max 크기 무시; 표 행의 auto 판정이 행 자신의 `height`만 봄;
    루트 높이 계산이 abs/fixed·transform 무시; 인라인 상대 위치 오프셋 퍼센트.
  - 인라인 안 float는 줄을 나눈 뒤 놓여 앞 내용 옆에 자리가 없어도 아래로 내려가지 않음; li 첫 블록이 flex/table/float면
    마커 없음; abs 상자는 줄에 실린 경우만 정적 위치; 인라인 안 float는 고유 폭 계산에서 빠짐.
  - flex: 높이가 정해진 세로 컨테이너엔 자동 최소 높이 없음; 세로 `flex-wrap` + `max-height` 줄바꿈 없음.
  - 대체 요소: `calc()` 퍼센트 높이는 폭 기준; `list-style-image`와 같은 src의 `<img>`를 marker로 오인(`display.rs` `role()`).
  - `flex.rs` / `table.rs`의 로컬 `clone()` 우회(E89-M3/M4)는 정리할 수 있습니다.
- **HTML / DOM:** fragment 파싱에 context element 없음(tree builder에 table/select 모드가 없어 지금은 문제 없음);
  `annotation-xml`이 scope 경계 아님; 스크립트가 넣은 `<script src>` 실행 안 함.
- **스타일 / 힌트:** `hints.rs`가 힌트 있는 요소마다 작은 스타일시트를 파싱합니다.
- **인라인 장식의 한계:** 가장자리가 별도 줄 항목이라 그 앞 공백에서 줄이 끊길 수 있고, 가장자리가 있는 줄에는
  bidi/justify가 적용되지 않습니다.
- **그 밖의 렌더링 결함:** 한중일 문자만 있는 양쪽 정렬 줄이 한 글자 정도 모자람; canvas 기울임체에 shear 없음;
  `pre-line`이 인라인 요소를 가로질러 공백을 잘라냄; `background` 위치의 오른쪽/아래 기준 길이 오프셋은 버림.
- **기능 후보:** 텍스트 선택/클립보드, `<select>` 드롭다운 UI, 기록 항목별 스크롤 복원, 증분 레이아웃.

## 6. 이 PC에만 있는 것

- 작업 메모리: `~/.claude/projects/-home-bwikbs-workspace-work-lwe-work2-starfish-rs/memory/`.
- 임시 작업 폴더(`/tmp/claude-1000/s/516009643522/scratchpad/`)는 재부팅하면 사라질 수 있습니다.
  - `hn/`, `rl/`, `wk/`: 실사이트 로컬 사본(HN에는 `triangle.svg` 포함)
  - `e94before/`: Epic 94 이전 릴리스 바이너리(`starfish`)·예제/실사이트 렌더(`ex/`, 기본 폭 800; 실사이트는 1000)와
    Wikipedia 프로필(`prof-wk.txt`), `e94after/`: 이후 (`e93before/`·`e92before/`는 이전 에픽 것)
  - `e91/`: 재현 페이지, `pmp.sh`(gdb 샘플링 프로파일러); `e92nd/`: Epic 92 통합 재현 페이지(`lk.html` 자물쇠 아이콘)
  - `demo.png`: `demo.html` 골든 PNG, `ovf2.html`: clip 60개 성능 페이지, `pick.sh`: 체리픽 스크립트
