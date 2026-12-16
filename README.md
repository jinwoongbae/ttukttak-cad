# 뚝딱캐드 (TtukttakCAD)

무료 2D/3D CAD 프로그램. Rust + wgpu + egui.

목표: 무료 프로그램 중 DWG가 가장 잘 열리고, 한글이 깨지지 않고, AutoCAD처럼 쓸 수 있는 CAD.

## 실행

```
cargo run --release -- [도면.dxf]
```

## 배포용 묶음 만들기

```
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

`dist\ttukttak-cad-<버전>-windows-x64\` 폴더와 같은 이름의 `.zip`이 생깁니다.
안에는 `ttukttak-cad.exe`, DWG 변환기(`libredwg\`), `LICENSE`, 이 README, 예제 도면이 들어 있습니다.
C 런타임을 exe 안에 넣어 빌드하므로(`.cargo/config.toml`) Visual C++ 재배포 패키지가 없는 PC에서도 실행됩니다.

[Inno Setup](https://jrsoftware.org/isdl.php) 7이 깔려 있으면 설치 파일 `dist\ttukttak-cad-<버전>-setup.exe`도 함께 만듭니다(`installer\ttukttak-cad.iss`).

- 기본은 "나만 설치"라 관리자 권한 없이 설치되고, 설치 중에 모든 사용자용을 고를 수도 있습니다.
- 시작 메뉴 바로가기, 바탕화면 바로가기(선택), "연결 프로그램" 목록 등록, DXF/DWG 기본 프로그램 지정(선택, 기본은 꺼짐), 설정 앱에서 제거.
- 아이콘은 `scripts\make_icon.py`로 그립니다(`assets\icon.ico`, `build.rs`가 exe에 넣음).
- 코드 서명: [Code signing policy](CODE_SIGNING_POLICY.md). SignPath Foundation의 무료 서명을 신청할 준비가 되어 있고, 승인 전까지는 서명이 없어 처음 실행할 때 Windows SmartScreen 경고가 뜰 수 있습니다.
- GitHub에 `v0.1.0` 같은 태그를 올리면 `.github/workflows/release.yml`이 빌드·(승인 후) 서명·릴리스까지 합니다.

## 기능

- **그리기:** 선(L), 구성선(XL: 끝없는 선, H 수평·V 수직) / 광선(RAY), 폴리선(PL), 원(C), 호(A, 3점), 사각형(REC), 점(PO), 타원(EL)
- **해치(H):** 내부 점 클릭 → 선·호·원·폴리선·타원·스플라인이 교차하거나 맞닿아 만든 가장 작은 영역과 그 안의 섬을 자동으로 찾음(삐져나온 선은 무시). 패턴(P) SOLID·ANSI31·ANSI37·NET·BRICK·EARTH 등, 축척(S), 각도(A). 커서 위치에 결과를 미리 표시
- **블록:** 만들기(B: 객체 선택 → 이름 → 기준점), 삽입(I: 이름, 축척 S, 회전 R, 속성 값 입력), 분해(X), 블록 편집기(BE 또는 블록 더블클릭 → 평소 도구로 수정 → BC 또는 "저장하고 닫기": 모든 삽입과 그 블록을 품은 블록에 반영, 실행 취소 한 번으로 되돌림), 속성 정의(ATT: 태그·프롬프트·기본값, 숨김·고정), 기준점 바꾸기(블록 편집기에서 BASE 또는 "기준점" 버튼: 기존 삽입은 제자리에 남음). 블록 편집 후 속성 정의가 바뀌면 삽입의 속성을 맞춤(값은 유지, 바뀌지 않은 속성은 위치·글꼴 그대로). DXF의 블록·속성(ATTRIB)·중첩 블록을 펼치지 않고 그대로 읽고 저장. 같은 블록의 삽입은 정의 하나를 공유하고, 블록 안 객체는 자기 레이어·색(0번 레이어·BYBLOCK은 삽입의 것을 따름)으로 표시. 속성 패널에서 위치·축척·회전·속성 값 편집
- **가림 영역 / 이미지:** 가림 영역(WIPEOUT·WO: 점을 찍고 Enter, 먼저 그린 것을 배경색으로 가림), 이미지 붙이기(IMAGEATTACH·IM: PNG·JPG·BMP·TIF·GIF 파일 → 삽입점 → 폭). 그린 순서대로 겹치고, 블록 안의 가림 영역(문자 뒤 바탕 등)도 그대로. 이미지는 파일을 연결만 하며 원래 경로나 도면과 같은 폴더에서 찾음. 잘린(클립) 이미지·회전된 이미지 표시. 문서 속성에서 테두리 표시 켜고 끄기. DXF(R2000)로 읽고 저장, R12에는 윤곽선만
- **치수:** 선형(DLI, 커서 방향으로 가로/세로), 정렬(DAL), 각도(DAN: 두 선, 호, 원 또는 Enter 후 세 점), 반지름(DRA), 지름(DDI). 속성 패널에서 문자 대체(`<>` = 측정값)·높이
- **수정:** 이동(M), 복사(CO), 회전(RO), 축척(SC), 대칭(MI), 간격띄우기(O), 지우기(E), 그립 편집
- **자르기(TR) / 연장(EX):** 다른 모든 객체가 경계. 자를 부분에 커서를 올리면 빨갛게 미리 표시
- **모깎기(F) / 모따기(CHA):** 선 두 개 또는 폴리선(사각형 등)의 이웃한 두 변. R/D로 반지름·거리 지정
- **문자:** 문자(DT, 한 줄씩 이어 쓰기), 더블클릭으로 내용 편집, 속성 패널에서 높이·회전·정렬·스타일 변경
- **3D:** 상자(BOX), 돌출(EXT: 닫힌 폴리선/원 → 솔리드 메쉬). 앞/옆 보기에서는 세로 작업면에 그립니다.
- **입력:** 명령줄(한/영 상태 무관: `ㅣ` = L), 좌표 `100,50` · `@30,0` · `@50<45`, 커서 방향 거리 직접 입력, Enter/Space/오른쪽 클릭 = 확인·반복
- **객체 스냅(F3):** 끝점, 중간점, 중심, 사분점, 교차점, 수직, 노드, 근처점
- **직교(F8), 그리드(F7)**, 창 선택(왼→오) / 교차 선택(오→왼), Shift+클릭 해제
- **실행 취소/다시 실행**, 속성 패널에서 레이어·색상·좌표·반지름·길이 편집
- **레이어:** 추가, 현재 레이어, 켜기/끄기, 색상, 선 종류, 이름 바꾸기(더블클릭)
- **선 종류:** 파선(DASHED)·숨은선(HIDDEN)·중심선(CENTER)·일점쇄선(DASHDOT)·이점쇄선(PHANTOM)·점선(DOT)과 도면에 정의된 선 종류. 레이어별(ByLayer)·블록별(ByBlock)·객체별 지정, 도면 전체 선 종류 축척(LTSCALE)과 객체별 축척. 점선 간격은 도면 단위라 확대해도 종이에서처럼 유지되고, 블록 안에서는 삽입 축척을 따름. 너무 촘촘해 보이지 않는 점선은 실선으로 그림
- **파일:** DWG 열기(R13~2018 등 모든 버전, GNU LibreDWG `dwg2dxf`로 변환해 읽음 — `third_party/libredwg` 참고. DWG로 연 도면은 DXF로 저장), DXF 열기(ASCII, CP949/UTF-8, 블록 펼침, TEXT/MTEXT/속성/치수, ELLIPSE/SPLINE/HATCH, 표 ACAD_TABLE, 지시선 LEADER·다중 지시선 MULTILEADER, 다중선 MLINE, 구성선 XLINE/RAY, 호 길이 치수, 선 종류 LTYPE, 동적 블록의 숨김 상태 반영. 통과점만 있는 스플라인은 그 점들을 지나는 3차 곡선으로 그림), DXF 저장(R2000/AC1015, CP949 — 해치 패턴·치수·타원·스플라인·여러 줄 문자를 그대로 유지, 이 프로그램이 저장한 치수는 다시 열어도 치수로 편집 가능), 파일 → R12 DXF로 내보내기(구버전 프로그램용: 해치·치수는 블록, 타원·스플라인은 폴리선)

### 글꼴

도면의 문자 스타일이 지정한 SHX 글꼴(romans.shx, 한글 빅폰트 whgtxt.shx 등)을 다음 순서로 찾아 씁니다.

1. 도면 파일이 있는 폴더 (그 안의 `fonts` 폴더 포함)
2. `%APPDATA%\ttukttak-cad\fonts`
3. 프로그램 폴더의 `fonts`
4. 설치된 AutoCAD의 `Fonts` 폴더

찾지 못한 글자는 맑은 고딕으로 그립니다. AutoCAD SHX 글꼴은 Autodesk 저작물이라 함께 배포하지 않습니다.

| 조작 | 동작 |
|---|---|
| 휠 | 커서 위치 기준 확대/축소 |
| 가운데 드래그 | 이동 |
| 오른쪽 드래그 / Shift+가운데 드래그 | 회전 |
| Z · Home · 가운데 더블클릭 | 전체 보기 |

## 확인용 (헤드리스)

```
cargo run -- --shot samples/sample.dxf out.png [top|front|right|iso] [1280x800]
cargo run -- --script samples/demo_script.txt out.png iso
```

`--script`는 명령줄 입력을 한 줄씩 실행합니다(빈 줄 = Enter, `#select 0 3`, `#pick 번호 x,y`, `#open`, `#save`).
`samples/make_sample.py`는 테스트 도면(CP949, 블록·대칭 삽입, 볼록 폴리선, 3D 면, 3D 폴리선)을 만듭니다.

## 다음 단계

1. 기하 공차(TOLERANCE), 동적 블록의 상태 전환
2. 3D 솔리드 불리언 (OpenCASCADE) — DWG의 3DSOLID/REGION 표시 포함

## 라이선스

DWG 읽기에 쓰는 GNU LibreDWG(GPL-3.0-or-later)와 GNU libiconv(LGPL)는 `third_party/libredwg`에 출처·검증 정보와 함께 들어 있습니다.

GPL-3.0-or-later
