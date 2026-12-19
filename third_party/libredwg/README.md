# LibreDWG (DWG 읽기·저장)

뚝딱캐드는 DWG 파일을 GNU LibreDWG의 `dwg2dxf`로 DXF(R2000)로 바꾼 뒤 엽니다.
DWG로 저장할 때는 DXF로 쓴 뒤 `dxf2dwg`로 DWG(R2000)로 바꿉니다(LibreDWG의 DWG 쓰기는 실험 기능이라
사용자가 ODA File Converter를 설치해 두었으면 그쪽을 먼저 씁니다 — ODA 변환기는 배포 허락이 없어 여기에 넣지 않습니다).
동적 블록이 있으면 `dwg2dxf`가 DXF에 넣지 않는 가시성 상태를 `dwgread`(JSON 출력)로 따로 읽습니다.
이 폴더의 파일은 LibreDWG 공식 Windows 배포판에서 그대로 가져온 것입니다.

| 파일 | 출처 | 라이선스 |
|---|---|---|
| `dwg2dxf.exe`, `dwgread.exe`, `dxf2dwg.exe`, `libredwg-0.dll` | LibreDWG 0.15 | GPL-3.0-or-later |
| `libiconv-2.dll` | 같은 배포판에 포함된 GNU libiconv | LGPL-2.1-or-later |

- 배포판: <https://github.com/LibreDWG/libredwg/releases/download/0.15/libredwg-0.15-win64.zip>
  - SHA-256: `d1470a554df855d6adc6423e6e6dc564ff1ac64506d552c34816ce6b454e23da`
  - 서명: Reini Urban(LibreDWG 관리자) 키 `38A4 167B 0DB6 9E49 C5F7 216C B8C2 8866 AB27 A7A2`로 서명 확인됨
- 소스: <https://github.com/LibreDWG/libredwg/releases/download/0.15/libredwg-0.15.tar.xz>
- GNU libiconv 소스: <https://ftp.gnu.org/pub/gnu/libiconv/>

GPL-3.0 전문은 저장소 최상위의 `LICENSE`에 있습니다.

## 배포할 때

설치 프로그램에는 이 폴더를 프로그램 폴더 아래 `libredwg`로 넣습니다
(`뚝딱캐드.exe` 옆의 `libredwg\dwg2dxf.exe`).

GPL은 실행 파일을 배포하는 쪽이 그에 맞는 소스를 받을 수 있게 하도록 요구합니다.
설치 프로그램을 배포할 때는 위 소스 묶음(`libredwg-0.15.tar.xz`)과 libiconv 소스를
같은 다운로드 페이지에 함께 올려 두세요.
