# Code signing policy (코드 서명 정책)

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

SignPath의 무료 코드 서명을 사용하며, 인증서는 SignPath Foundation이 발급합니다.
그래서 서명된 파일의 게시자(Publisher)는 "SignPath Foundation"으로 표시됩니다.

## 무엇에 서명하나

- 이 저장소의 소스에서 GitHub Actions(`.github/workflows/release.yml`)가 자동으로 빌드한 파일만 서명합니다.
  - `ttukttak-cad.exe` (프로그램)
  - `ttukttak-cad-<버전>-setup.exe` (설치 프로그램)
- 함께 배포하는 LibreDWG 파일(`libredwg\` 폴더)은 다른 프로젝트의 것이라 서명하지 않습니다.
- 모든 서명 요청은 아래 승인자가 SignPath에서 직접 확인하고 승인해야 진행됩니다.

## 팀 역할

| 역할 | 사람 |
|---|---|
| 작성자 (Committers and reviewers) | [@jinwoongbae](https://github.com/jinwoongbae) |
| 승인자 (Approvers) | [@jinwoongbae](https://github.com/jinwoongbae) |

팀원 모두 GitHub와 SignPath 계정에 2단계 인증(MFA)을 사용합니다.
바깥에서 들어온 변경(풀 리퀘스트)은 작성자가 검토한 뒤에만 합칩니다.

## 개인정보

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

이 프로그램은 사용자나 설치·운영하는 사람이 직접 요청하지 않는 한 어떤 정보도 다른 네트워크 시스템으로 보내지 않습니다.
뚝딱캐드는 인터넷에 연결하지 않으며, 광고·사용 통계·자동 업데이트 기능이 없습니다.
