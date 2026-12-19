//! Command-line input run without a window: `--script` files, and the
//! help that tells an assistant (or a person) how to write them.

use crate::app::describe;
use crate::entities::drawing::api::{dwg, dwg_write};
use crate::entities::session::{self, Session};

/// What the command line understands, shared by `--commands` and the
/// MCP server's run_commands.
macro_rules! commands {
    () => {
        "좌표: x,y 또는 x,y,z (절대), @dx,dy (앞 점에서 상대), @거리<각도 (극좌표, 각도는 도).
숫자 하나만 넣으면 앞 점에서 그 거리만큼 (원의 반지름처럼 숫자를 묻는 곳에서는 그 값).
명령 (영어 줄임말 또는 한글):
 그리기: L/선, PL/폴리선, REC/사각형, C/원, A/호, EL/타원, PO/점, XL/구성선, RAY/광선, H/해치, DT/문자
 치수: DLI/선형치수, DAL/정렬치수, DRA/반지름치수, DDI/지름치수, DAN/각도치수
 고치기 (먼저 객체를 고르기): M/이동, CO/복사, RO/회전, SC/축척, MI/대칭, E/지우기, X/분해, O/간격띄우기, TR/자르기, EX/연장, F/모깎기, CHA/모따기
 블록: B/블록, I/삽입   3D: BOX/상자, EXT/돌출, UNI/합집합, SU/차집합, IN/교집합
 U 또는 UNDO: 되돌리기, REDO: 다시
명령마다 묻는 것이 기록에 나오니(예: \"원: 반지름 지정\") 그것을 보고 다음 값을 넣으면 됩니다."
    };
}

pub const MCP_COMMANDS: &str = concat!(
    "뚝딱캐드 명령줄에 한 줄씩 입력합니다 (사람이 명령줄에 치는 것과 같음).
명령을 시작한 뒤 그 명령이 묻는 값을 차례로 넣고, 빈 문자열 \"\"은 Enter입니다.
",
    commands!(),
    "
예) 선: [\"L\", \"0,0\", \"100,0\", \"100,50\", \"\"]
예) 사각형: [\"REC\", \"0,0\", \"@200,100\"]
예) 원: [\"C\", \"50,50\", \"25\"]
예) 문자: [\"DT\", \"10,10\", \"5\", \"0\", \"거실\", \"\"]
결과로 명령줄 기록(물음과 입력, 오류)과 지금 명령이 묻고 있는 것이 돌아옵니다. 명령이 끝나지 않았으면 다음 호출에서 이어서 넣을 수 있습니다."
);

pub const SCRIPT_COMMANDS: &str = concat!(
    "스크립트 파일 (--script): 명령줄에 칠 것을 한 줄에 하나씩. 빈 줄은 Enter.
",
    commands!(),
    "
#으로 시작하는 줄:
 #open <도면.dxf|dwg>        도면 열기 (없으면 빈 새 도면에서 시작)
 #layer <이름> [색] [선종류]  레이어를 만들거나 바꾸고 현재 레이어로 (색: 1~255, 빨강/노랑/초록/하늘/파랑/자홍/흰색/회색, #rrggbb)
 #select all | <번호>…       객체 고르기 (번호는 --info나 --json의 index)
 #select none                고른 것 풀기
 #pick <번호> <x,y>          그 객체를 그 점에서 클릭 (자르기·모깎기처럼 객체를 묻는 명령에)
 #save <도면.dxf|dwg>        저장 (DWG: ODA File Converter가 있으면 그것으로, 없으면 LibreDWG 실험 기능)
 # 그 밖                      설명 (무시)
예)
#layer 벽체 빨강
REC
0,0
@6000,4000
#layer 가구 4
C
1500,2000
600
DT
2600,3300
250
0
거실

#save C:/도면/평면도.dxf"
);

pub const USAGE: &str = "뚝딱캐드 (TtukttakCAD) — 무료 2D/3D CAD

사용법:
  ttukttak-cad [도면.dxf|dwg …]        창으로 열기 (여러 개는 탭으로)
  ttukttak-cad --help                  이 도움말
  ttukttak-cad --commands              스크립트에 쓰는 명령과 예
  ttukttak-cad --info <도면> [--all]    도면 요약과 객체 목록을 JSON으로 (기본 200개, --all이면 전부)
  ttukttak-cad --script <스크립트.txt> [그림.png] [top|front|right|iso] [가로x세로] [--json]
        명령을 실행합니다. 명령줄 기록(> 입력, 오류: …)을 출력하고, 그림 파일을 주면
        결과를 그림으로 남깁니다. --json이면 끝에 도면 요약과 객체 목록을 JSON으로.
        명령 오류가 있으면 종료 코드 1.
  ttukttak-cad --shot <도면> <그림.png> [top|front|right|iso] [가로x세로] [sheet:N]
        도면을 그림으로
  ttukttak-cad --mcp                   AI 도구용 MCP 서버 (stdin/stdout)
";

/// Runs a script on `s`, line by line. Directive results and errors go to
/// the session's log, like typed commands; a file that cannot be opened
/// or saved stops the script.
pub fn run(s: &mut Session, text: &str) -> Result<(), String> {
    for (no, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix('#') else {
            s.submit(line);
            continue;
        };
        let at = |e: String| format!("{}번째 줄: {e}", no + 1);
        let mut parts = rest.split_whitespace();
        match parts.next() {
            Some("open") => {
                let p = std::path::PathBuf::from(rest.trim_start()["open".len()..].trim());
                crate::entities::drawing::text::set_drawing_dir(p.parent());
                let (doc, _) = dwg::load_path(&p).map_err(|e| at(format!("{}: {e}", p.display())))?;
                s.set_document(doc, Some(p.clone()));
                s.info(format!("열었습니다: {} (객체 {}개)", p.display(), s.doc.entities.len()));
            }
            Some("layer") => {
                let Some(name) = parts.next() else {
                    s.error("#layer 이름 [색] [선종류]");
                    continue;
                };
                let color = match parts.next().map(|c| describe::parse_color(&serde_json::Value::String(c.into()))).transpose() {
                    Ok(c) => c,
                    Err(e) => {
                        s.error(e);
                        continue;
                    }
                };
                let lt = parts.next();
                let existed = describe::set_layer(s, name, color, lt, None, true);
                s.info(format!("레이어 {name} {} (현재 레이어)", if existed { "바꿈" } else { "만듦" }));
            }
            Some("pick") => {
                // #pick <entity> <x,y[,z]>: click an object at a point.
                let i = parts.next().and_then(|v| v.parse::<usize>().ok());
                let p = parts.next().and_then(|v| session::parse_point(v, None, glam::DVec3::Z));
                match (i, p) {
                    (Some(i), Some(p)) if i < s.doc.entities.len() => s.feed(session::command::Input::Pick(Some(i), p)),
                    _ => s.error("#pick 번호 x,y (번호는 있는 객체)"),
                }
            }
            Some("select") => {
                let items: Vec<&str> = parts.collect();
                if items != ["all"] {
                    s.clear_selection();
                }
                match items.as_slice() {
                    ["all"] => s.select_all(),
                    ["none"] => {}
                    _ => {
                        let n = s.doc.entities.len();
                        let ix: Vec<usize> = items.iter().filter_map(|x| x.parse().ok()).filter(|&i| i < n).collect();
                        if ix.len() != items.len() {
                            s.error(format!("#select: 없는 번호가 있습니다 (객체는 0~{}번)", n.saturating_sub(1)));
                        }
                        s.select(ix, false);
                    }
                }
                s.info(format!("{}개 고름", s.sel.len()));
            }
            Some("save") => {
                let p = std::path::PathBuf::from(rest.trim_start()["save".len()..].trim());
                match dwg_write::write_file(&s.doc, &p).map_err(at)? {
                    Some(saved) => {
                        s.info(saved.message(&p));
                        if let Some(w) = saved.warning {
                            s.error(w);
                        }
                    }
                    None => s.info(format!("저장했습니다: {}", p.display())),
                }
                s.modified = false;
                s.path = Some(p);
            }
            _ => {} // a comment
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_in_the_help_runs() {
        let dir = std::env::temp_dir().join(format!("ttcad-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("평면도.dxf");
        let example = SCRIPT_COMMANDS.split("예)\n").nth(1).unwrap().replace("C:/도면/평면도.dxf", f.to_str().unwrap());
        let mut s = Session::new(crate::app::commands::by_name);
        run(&mut s, &example).unwrap();
        let (log, errors) = describe::log_text(&s);
        assert_eq!(errors, 0, "{log}");
        assert_eq!(s.doc.entities.len(), 3, "{log}");
        assert!(s.cmd.is_none(), "{log}");
        assert_eq!(s.doc.layers[s.doc.entities[0].layer].name, "벽체");
        assert_eq!(s.doc.layers[s.doc.entities[1].layer].name, "가구");
        assert!(f.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_lines_are_reported_not_fatal() {
        let mut s = Session::new(crate::app::commands::by_name);
        run(&mut s, "없는명령\n#select 7\n#layer 벽 300\nC\n0,0\n5\n").unwrap();
        let (log, errors) = describe::log_text(&s);
        assert_eq!(errors, 3, "{log}");
        assert_eq!(s.doc.entities.len(), 1, "{log}");
        assert!(run(&mut s, "#open Z:/없는/파일.dxf").is_err());
    }
}
