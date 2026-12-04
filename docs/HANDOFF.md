# 인수인계 — starfish-rs (2026-12-04 기준)

이 문서는 이 저장소 작업을 이어받는 에이전트를 위한 것입니다. 맨 위부터 읽으면
"지금 어디까지 했고, 다음에 무엇을 어떻게 하며, 무엇을 지켜야 하는지"를 알 수
있게 정리했습니다. 최근 완료된 에픽의 계획과 통합 기록은 `docs/ROADMAP-epic89.md`에
있습니다.

## 0. 현재 상태 요약

- 저장소: `git@github.com:bwikbs/starfish-rs.git`, 브랜치 `main` (`origin/main`과 같음).
- 마지막 기능 커밋: `0ca8de3 E89-M7: integration — lazy-clone intrinsic probe, float CB fix, bench, roadmap`.
- **Epic 1–89 완료.** 최근 작업:
  - Epic 86: HTTPS·쿠키·리다이렉트
  - Epic 87: 테두리 변별, 시스템 글꼴 대체, UA 기본 스타일
  - Epic 88: 한중일 줄바꿈, 인라인 배경/테두리 장식, 합성 기울임, 블록 대체 요소
  - Epic 89: shrink-to-fit 고유 폭, flex 블록화·자동 최소 크기, 표 열 폭·세로 정렬, HTML 표현 속성 힌트, 인라인 `vertical-align`
- 현재 진행 중인 에픽은 없으며, 이전 미완성 worktree와 WIP 패치도 모두 정리되었습니다.
  다음 작업은 사용자 지시에 따라 **Epic 90**을 계획하거나 §5 백로그에서 선정합니다.
- Epic 89 직전에 별도 커밋으로 고친 것:
  - `260e54d`: `@media (min-width: 30em)`의 em/rem 단위.
  - `f92b4aa`: `overflow` 클립 합성을 클립 영역으로 한정.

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
cargo test --workspace                       # 전체 테스트 (2,314개)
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

## 4. Epic 89 완료 요약

상세 내용은 `docs/ROADMAP-epic89.md`에 있습니다.

### 4.1 커밋 내역 (`11c2099` → `0ca8de3`)

| 커밋 | 마일스톤 | 요약 |
|------|---------|------|
| `11c2099` | E89-M1 | 계획 + `layout/src/intrinsic.rs`(`content_widths`), `style::VerticalAlign` |
| `62586ed` | E89-M2 | float, inline-block, 절대/고정 위치 상자 shrink-to-fit, ruby 특수 처리 제거 (`block.rs`) |
| `2d593aa` | E89-M3 | flex/grid 인라인 자식 블록화, `flex-basis: auto` max-content, 자동 최소 크기 (`boxtree.rs`, `flex.rs`) |
| `1e8aac9` | E89-M4 | 표 셀 고유 폭(`content_widths`), 열별 min/max 자동 표 레이아웃, 셀 `vertical-align` (`table.rs`) |
| `85a376c` | E89-M5 | HTML 표현 속성 힌트 (`hints.rs`, `cascade.rs`, 캐시 정합성 테스트) |
| `8f72d43` | E89-M6 | 인라인 줄 레이아웃 CSS 2.1 `vertical-align` 및 인라인 장식 연동 (`inline.rs`) |
| `0ca8de3` | E89-M7 | 통합: 지연 클론 프로브, `replaced_block` 고유 폭, float 컨테이닝 블록 버그 수정, `BENCH.md` 갱신 |

### 4.2 통합(M7)에서 발견해 수정한 것

- `intrinsic::content_widths`: 라이브 `LayoutBox`를 제자리에서 폭 0으로 탐침하면
  `inline::collect_stale_line`이 줄 경계 공백과 `InlineBox` 가장자리를 잃어버리는 문제가 있어,
  캐시 미스 시 지연 클론을 탐침하도록 수정했습니다. 또한 `replaced_block`에 대해
  `b.dimensions.content.width`를 반환하도록 보완했습니다.
- `block::layout_block_children`: `place_float`, `clear`, `flow-root` 플로트 포함 계산이
  자신의 콘텐츠 영역(`d`) 대신 부모의 컨테이닝 블록(`containing`)을 넘기던 기존 버그를 수정했습니다.
- `docs/examples/e89.html`: `<p>` 안의 `<div>`로 인해 HTML5 파서가 `<p>`를 조기 닫던 마크업을 `<div>`로 수정했습니다.
- `#[allow(dead_code)]` 및 미사용 `MeasureKind::TableCellWidth`를 제거하고,
  `measure_cache_dedupes_multipass` 기대값을 18 → 27 (셀당 `MaxContent` + `MinContent` + `TableCellHeight`)로 갱신했습니다.

### 4.3 재현 자료 및 참고 수치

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

**참고 수치** (Epic 89 이후 릴리스, `--frames 20`, width 800):

| 페이지 | 프레임당 렌더 (median) |
|--------|------------------------|
| `docs/examples/demo.html` | 0.4 ms |
| `docs/examples/e79.html` | 0.7 ms |
| `docs/examples/e81.html` | 0.8 ms |
| `docs/examples/e82.html` | 3.2 ms |
| `docs/examples/e88.html` | 1.0 ms (첫 렌더 86.1 ms) |
| `docs/examples/e89.html` | 1.3 ms (첫 렌더 40.4 ms) |
| HN 로컬 사본 (800×1451) | 49.3 ms (1–30번 기사 제목·힌트·배경 전부 렌더) |

## 5. Epic 90+ 백로그 (조사된 것)

- **페인트:** 클립·opacity·transform·clip-path 레이어가 여전히 **페이지 전체 크기
  픽스맵**을 할당합니다. 합성은 `f92b4aa`에서 클립 영역으로 줄였지만 할당 비용이 남아,
  `overflow:hidden` div 60개가 프레임당 약 100 ms입니다. 레이어를 경계 크기로 할당하거나,
  내용이 넘치지 않는 클립을 생략하는 방안이 있습니다.
- **네트워크:** 하위 리소스(이미지·CSS·JS)를 순차로 받습니다. HN 원격 렌더 2.1 s vs 로컬 0.7 s.
- **스타일 / 힌트:**
  - `font-size` longhand 키워드(`x-small`…`xxx-large`)가 지원되지 않습니다(현재 `hints.rs`는 px 값으로 우회).
  - `hints.rs`가 힌트 있는 요소마다 작은 스타일시트(`*{...}`)를 파싱합니다. 직접 선언을 생성하면 HN 등 힌트가 많은 페이지의 프레임 비용을 줄일 수 있습니다.
- **레이아웃:**
  - `flex.rs` / `table.rs`에 M3/M4 단계에서 넣어 둔 로컬 `clone()` 우회는 M7에서 `intrinsic::content_widths`가 지연 클론을 하도록 바뀐 뒤 중복이므로 정리할 수 있습니다.
  - 인라인 요소 안의 블록(`<a><div style="width:10px">`) 분할이 없어 HN 투표 화살표 폭이 0 px로 측정됩니다.
  - Wikipedia 레이아웃 겹침 및 rust-lang.org 히어로/푸터 겹침(abs/grid/flex 상호작용)을 Epic 89 이후 상태에서 다시 진단해야 합니다.
- **글꼴:** 페이지마다 `FontDb`를 새로 만듭니다(시스템 글꼴 스캔이 반복됨).
- **인라인 장식의 한계:**
  - 가장자리가 별도 줄 항목이어서, 그 앞 공백에서 줄이 끊길 수 있습니다.
  - 가장자리가 있는 줄에는 bidi/justify가 적용되지 않습니다.
- **그 밖의 렌더링 결함:**
  - 한중일 문자만 있는 양쪽 정렬 줄이 한 글자 정도 모자랍니다.
  - canvas 기울임체에 shear가 적용되지 않습니다.
  - `pre-line`이 인라인 요소를 가로질러 공백을 잘라냅니다.
- **기능 후보:** 텍스트 선택/클립보드, `<select>` 드롭다운 UI, 기록 항목별 스크롤 복원,
  증분 레이아웃.

## 6. 이 PC에만 있는 것

- 작업 메모리: `~/.claude/projects/-home-bwikbs-workspace-work-lwe-work2-starfish-rs/memory/`.
- 임시 작업 폴더(`/tmp/claude-1000/...`)에 있는 것들은 재부팅하면 사라질 수 있습니다.
  - HN·rust-lang 사본, 축소 재현 파일, 이전 비교용 렌더(`before-hn.png`, `before-rl.png`, `before-stf.png`)
  - `/tmp/after-hn.png`, `/tmp/after-rl.png`, `/tmp/e89-m7-fixed.png`, `/tmp/demo-base.png`
