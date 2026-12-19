//! The tools the server offers, and the drawing they work on.

use crate::app::describe;
use crate::app::headless::{Gpu, view_named};
use crate::entities::drawing::api::{dwg, dwg_write};
use crate::entities::drawing::model::{Document, EntColor};
use crate::entities::session::Session;
use serde_json::{Value, json};
use std::path::PathBuf;


pub fn list() -> Value {
    json!([
        {
            "name": "run_commands",
            "description": crate::app::script::MCP_COMMANDS,
            "inputSchema": {"type": "object", "properties": {
                "commands": {"type": "array", "items": {"type": "string"}, "description": "명령줄에 넣을 줄들. \"\"은 Enter."}
            }, "required": ["commands"]}
        },
        {
            "name": "render",
            "description": "지금 도면을 그림(PNG)으로 봅니다. 그린 결과를 확인할 때 씁니다. 고른 객체는 강조되어 보입니다.",
            "inputSchema": {"type": "object", "properties": {
                "view": {"type": "string", "enum": ["top", "front", "right", "iso"], "description": "보는 방향 (기본 top = 평면)"},
                "width": {"type": "integer", "description": "가로 픽셀 (기본 1024, 최대 4096)"},
                "height": {"type": "integer", "description": "세로 픽셀 (기본 768, 최대 4096)"}
            }}
        },
        {
            "name": "drawing_info",
            "description": "도면의 요약: 파일, 저장 안 한 변경, 객체 수, 범위, 레이어 목록, 현재 레이어, 고른 객체, 명령줄이 묻고 있는 것.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "list_entities",
            "description": "객체 목록: 번호, 종류, 레이어, 색, 위치(점, 반지름, 꼭짓점, 글자 등)와 범위. 번호는 select와 set_properties에 씁니다.",
            "inputSchema": {"type": "object", "properties": {
                "offset": {"type": "integer", "description": "몇 번째부터 (기본 0)"},
                "limit": {"type": "integer", "description": "몇 개까지 (기본 200)"},
                "layer": {"type": "string", "description": "이 레이어의 객체만"}
            }}
        },
        {
            "name": "select",
            "description": "객체를 고릅니다. 이동·복사·회전·지우기 같은 고치기 명령은 고른 객체에 적용됩니다.",
            "inputSchema": {"type": "object", "properties": {
                "indices": {"type": "array", "items": {"type": "integer"}, "description": "고를 객체 번호"},
                "all": {"type": "boolean", "description": "보이는 객체 모두"},
                "add": {"type": "boolean", "description": "지금 고른 것에 더하기 (기본은 새로 고르기)"}
            }}
        },
        {
            "name": "set_layer",
            "description": "레이어를 만들거나 바꿉니다. 기본으로 그 레이어를 현재 레이어로 정해, 다음에 그리는 객체가 그 레이어에 들어갑니다.",
            "inputSchema": {"type": "object", "properties": {
                "name": {"type": "string"},
                "color": {"description": "색 번호(1 빨강, 2 노랑, 3 초록, 4 하늘, 5 파랑, 6 자홍, 7 흰색/검정, 8 회색 … 255), 색 이름, 또는 \"#rrggbb\""},
                "linetype": {"type": "string", "description": "선 종류 (예: Continuous, DASHED, CENTER, HIDDEN)"},
                "visible": {"type": "boolean"},
                "current": {"type": "boolean", "description": "현재 레이어로 (기본 true)"}
            }, "required": ["name"]}
        },
        {
            "name": "set_properties",
            "description": "객체의 레이어나 색, 선 종류를 바꿉니다.",
            "inputSchema": {"type": "object", "properties": {
                "indices": {"type": "array", "items": {"type": "integer"}},
                "layer": {"type": "string", "description": "옮길 레이어 (없으면 만듦)"},
                "color": {"description": "\"bylayer\", \"byblock\", 색 번호, 색 이름 또는 \"#rrggbb\""},
                "linetype": {"type": "string", "description": "\"bylayer\" 또는 선 종류 이름"}
            }, "required": ["indices"]}
        },
        {
            "name": "new_drawing",
            "description": "빈 새 도면으로 시작합니다 (저장 안 한 지금 도면은 버려집니다).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "open_drawing",
            "description": "DXF 또는 DWG 파일을 엽니다.",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "description": "파일 경로 (절대 경로 권장)"}
            }, "required": ["path"]}
        },
        {
            "name": "save_drawing",
            "description": "도면을 저장합니다. 확장자로 형식을 정합니다: .dxf(R2000, 거의 모든 CAD에서 열림) 또는 .dwg(AutoCAD 형식. 사용자가 ODA File Converter를 설치했으면 그것으로 정확하게, 아니면 LibreDWG로 저장하며 실험 기능임을 알림). 받는 사람이 DWG를 원할 때만 .dwg를 쓰세요.",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "description": ".dxf 또는 .dwg 파일 경로 (절대 경로 권장). 없으면 연 파일에."}
            }}
        }
    ])
}

pub struct Server {
    s: Session,
    gpu: Option<Gpu>,
}

fn text(t: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": t.into()}]})
}

fn fail(t: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": t.into()}], "isError": true})
}

fn pretty(v: &Value) -> Value {
    text(serde_json::to_string_pretty(v).unwrap_or_default())
}

fn new_session() -> Session {
    Session::new(crate::app::commands::by_name)
}

impl Server {
    pub fn new() -> Server {
        Server { s: new_session(), gpu: None }
    }

    /// A tool's answer; `None` when there is no such tool.
    pub fn call(&mut self, name: &str, a: &Value) -> Option<Value> {
        let r = match name {
            "run_commands" => self.run_commands(a),
            "render" => self.render(a),
            "drawing_info" => Ok(pretty(&describe::summary(&self.s))),
            "list_entities" => Ok(self.list_entities(a)),
            "select" => self.select(a),
            "set_layer" => self.set_layer(a),
            "set_properties" => self.set_properties(a),
            "new_drawing" => {
                self.s = new_session();
                Ok(text("빈 새 도면입니다."))
            }
            "open_drawing" => self.open(a),
            "save_drawing" => self.save(a),
            _ => return None,
        };
        Some(r.unwrap_or_else(fail))
    }

    fn run_commands(&mut self, a: &Value) -> Result<Value, String> {
        let lines: Vec<String> = match a.get("commands") {
            Some(Value::Array(v)) => v.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect(),
            Some(Value::String(s)) => s.lines().map(str::to_string).collect(),
            _ => return Err("commands: 문자열 배열이 필요합니다".into()),
        };
        let before = self.s.doc.entities.len();
        self.s.log.clear();
        for l in &lines {
            self.s.submit(l);
        }
        let (mut out, errors) = describe::log_text(&self.s);
        let now = self.s.doc.entities.len();
        out.push_str(&format!("\n객체 {before}개 → {now}개"));
        if self.s.cmd.is_some() || self.s.selecting {
            out.push_str(&format!("\n아직 진행 중: {}", self.s.prompt()));
        }
        Ok(if errors > 0 { json!({"content": [{"type": "text", "text": out}], "isError": errors == lines.len()}) } else { text(out) })
    }

    fn render(&mut self, a: &Value) -> Result<Value, String> {
        let dim = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d).clamp(16, 4096) as u32;
        let (w, h) = (dim("width", 1024), dim("height", 768));
        let view = a.get("view").and_then(Value::as_str).unwrap_or("top");
        if self.gpu.is_none() {
            self.gpu = Some(Gpu::new()?);
        }
        let png = self.gpu.as_ref().unwrap().render_png(&self.s, view_named(view), w, h)?;
        let n = self.s.doc.entities.len();
        let range = match self.s.doc.bounds() {
            Some((lo, hi)) => format!("범위 ({:.4}, {:.4}) ~ ({:.4}, {:.4})", lo.x, lo.y, hi.x, hi.y),
            None => "빈 도면".into(),
        };
        Ok(json!({"content": [
            {"type": "image", "data": super::base64(&png), "mimeType": "image/png"},
            {"type": "text", "text": format!("{view} 보기, {w}×{h}, 객체 {n}개, {range}")}
        ]}))
    }

    fn list_entities(&self, a: &Value) -> Value {
        let offset = a.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
        let layer = a.get("layer").and_then(Value::as_str);
        pretty(&describe::entities(&self.s.doc, layer, offset, limit))
    }

    fn indices(&self, a: &Value) -> Result<Vec<usize>, String> {
        let n = self.s.doc.entities.len();
        let v = a.get("indices").and_then(Value::as_array).ok_or("indices: 번호 배열이 필요합니다")?;
        v.iter()
            .map(|x| x.as_u64().map(|i| i as usize).filter(|&i| i < n).ok_or_else(|| format!("없는 객체 번호: {x} (객체는 0~{}번)", n.saturating_sub(1))))
            .collect()
    }

    fn select(&mut self, a: &Value) -> Result<Value, String> {
        if !a.get("add").and_then(Value::as_bool).unwrap_or(false) {
            self.s.clear_selection();
        }
        if a.get("all").and_then(Value::as_bool).unwrap_or(false) {
            self.s.select_all();
        } else if a.get("indices").is_some() {
            let ix = self.indices(a)?;
            self.s.select(ix, false);
        }
        Ok(text(format!("{}개 골랐습니다: {:?}", self.s.sel.len(), self.s.sel.iter().take(50).collect::<Vec<_>>())))
    }

    fn set_layer(&mut self, a: &Value) -> Result<Value, String> {
        let name = a.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).ok_or("name: 레이어 이름이 필요합니다")?.to_string();
        let color = a.get("color").map(describe::parse_color).transpose()?;
        let linetype = a.get("linetype").and_then(Value::as_str).map(str::to_string);
        let visible = a.get("visible").and_then(Value::as_bool);
        let current = a.get("current").and_then(Value::as_bool).unwrap_or(true);
        let existed = describe::set_layer(&mut self.s, &name, color, linetype.as_deref(), visible, current);
        Ok(text(format!("레이어 '{name}'{}{}", if existed { "을(를) 바꿨습니다" } else { "을(를) 만들었습니다" }, if current { " (현재 레이어)" } else { "" })))
    }

    fn set_properties(&mut self, a: &Value) -> Result<Value, String> {
        let ix = self.indices(a)?;
        let layer = a.get("layer").and_then(Value::as_str).map(str::to_string);
        let color: Option<EntColor> = a.get("color").map(describe::parse_ent_color).transpose()?;
        let linetype = a.get("linetype").and_then(Value::as_str).map(|s| if s.eq_ignore_ascii_case("bylayer") { String::new() } else { s.to_string() });
        if layer.is_none() && color.is_none() && linetype.is_none() {
            return Err("layer, color, linetype 중 하나는 있어야 합니다".into());
        }
        let n = ix.len();
        self.s.edit_doc(None, |d: &mut Document| {
            let li = layer.as_deref().map(|l| d.layer_index(l));
            if let Some(lt) = linetype.as_deref().filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("byblock")) {
                d.ensure_linetype(lt);
            }
            for i in ix {
                let e = &mut d.entities[i];
                if let Some(l) = li {
                    e.layer = l;
                }
                if let Some(c) = color {
                    e.color = c;
                }
                if let Some(lt) = &linetype {
                    e.linetype = lt.clone();
                }
            }
        });
        Ok(text(format!("객체 {n}개를 바꿨습니다.")))
    }

    fn open(&mut self, a: &Value) -> Result<Value, String> {
        let p = PathBuf::from(a.get("path").and_then(Value::as_str).ok_or("path가 필요합니다")?);
        crate::entities::drawing::text::set_drawing_dir(p.parent());
        let (doc, report) = dwg::load_path(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        self.s = new_session();
        self.s.set_document(doc, Some(p.clone()));
        let mut msg = format!("{}을(를) 열었습니다. 객체 {}개, 레이어 {}개 (글자 인코딩 {})", p.display(), self.s.doc.entities.len(), self.s.doc.layers.len(), report.encoding);
        if !report.unsupported.is_empty() {
            msg.push_str(&format!("\n읽지 못한 종류: {:?}", report.unsupported));
        }
        Ok(text(msg))
    }

    fn save(&mut self, a: &Value) -> Result<Value, String> {
        let p = match a.get("path").and_then(Value::as_str) {
            Some(p) => PathBuf::from(p),
            None => self.s.path.clone().ok_or("path가 필요합니다 (연 파일이 없음)")?,
        };
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dxf") || e.eq_ignore_ascii_case("dwg")) {
            return Err(format!("DXF(.dxf)나 DWG(.dwg)로 저장합니다: {}", p.display()));
        }
        if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty())
            && !dir.is_dir()
        {
            return Err(format!("폴더가 없습니다: {}", dir.display()));
        }
        let dwg = dwg_write::write_file(&self.s.doc, &p)?;
        self.s.path = Some(p.clone());
        self.s.modified = false;
        let n = self.s.doc.entities.len();
        Ok(text(match dwg {
            Some(saved) => {
                let mut m = format!("{} (객체 {n}개)", saved.message(&p));
                if let Some(w) = saved.warning {
                    m.push_str(&format!("\n주의: {w}"));
                }
                m
            }
            None => format!("{}에 저장했습니다 (객체 {n}개).", p.display()),
        }))
    }
}
