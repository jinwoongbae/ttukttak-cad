//! Every command by name: the session asks here what a typed name means.

use crate::entities::drawing::model::DimKind;
use crate::entities::drawing::solid;
use crate::entities::session::command::Command;
use crate::features::block::model::*;
use crate::features::dimension::model::*;
use crate::features::draw::model::*;
use crate::features::hatch::model::*;
use crate::features::image::model::*;
use crate::features::layout::model::*;
use crate::features::modify::model::*;
use crate::features::solid::model::*;
use crate::features::text::model::*;

/// Look up a command by name or alias (English or Korean).
pub fn by_name(name: &str) -> Option<Box<dyn Command>> {
    let n = name.trim().to_uppercase();
    Some(match n.as_str() {
        "L" | "LINE" | "선" => Box::new(LineCmd::default()),
        "XL" | "XLINE" | "구성선" => Box::new(XLineCmd::new(false)),
        "RAY" | "광선" => Box::new(XLineCmd::new(true)),
        "PL" | "PLINE" | "폴리선" => Box::new(PlineCmd::default()),
        "C" | "CIRCLE" | "원" => Box::new(CircleCmd::default()),
        "A" | "ARC" | "호" => Box::new(ArcCmd::default()),
        "REC" | "RECTANG" | "RECTANGLE" | "사각형" => Box::new(RectCmd::default()),
        "MV" | "MVIEW" | "뷰포트" => Box::new(MviewCmd::default()),
        "PO" | "POINT" | "점" => Box::new(PointCmd),
        "M" | "MOVE" | "이동" => Box::new(XformCmd::new(Xform::Move)),
        "CO" | "CP" | "COPY" | "복사" => Box::new(XformCmd::new(Xform::Copy)),
        "RO" | "ROTATE" | "회전" => Box::new(XformCmd::new(Xform::Rotate)),
        "SC" | "SCALE" | "축척" => Box::new(XformCmd::new(Xform::Scale)),
        "MI" | "MIRROR" | "대칭" => Box::new(XformCmd::new(Xform::Mirror)),
        "O" | "OFFSET" | "간격띄우기" => Box::new(OffsetCmd::default()),
        "E" | "ERASE" | "지우기" | "삭제" => Box::new(EraseCmd),
        "BOX" | "상자" => Box::new(BoxCmd::default()),
        "EXT" | "EXTRUDE" | "돌출" => Box::new(ExtrudeCmd::default()),
        "UNI" | "UNION" | "합집합" | "합치기" => Box::new(BoolCmd::new(solid::Op::Union)),
        "SU" | "SUBTRACT" | "차집합" | "빼기" => Box::new(BoolCmd::new(solid::Op::Subtract)),
        "IN" | "INTERSECT" | "교집합" => Box::new(BoolCmd::new(solid::Op::Intersect)),
        "EL" | "ELLIPSE" | "타원" => Box::new(EllipseCmd::default()),
        "H" | "BH" | "HATCH" | "BHATCH" | "해치" => Box::new(HatchCmd::default()),
        "DLI" | "DIMLINEAR" | "치수" | "선형치수" => Box::new(DimCmd::new(DimKind::Linear)),
        "DAL" | "DIMALIGNED" | "정렬치수" => Box::new(DimCmd::new(DimKind::Aligned)),
        "DRA" | "DIMRADIUS" | "반지름치수" => Box::new(DimCmd::new(DimKind::Radius)),
        "DDI" | "DIMDIAMETER" | "지름치수" => Box::new(DimCmd::new(DimKind::Diameter)),
        "DAN" | "DIMANGULAR" | "각도치수" => Box::new(DimCmd::new(DimKind::Angular)),
        "B" | "BLOCK" | "블록" => Box::new(BlockCmd::default()),
        "ATT" | "ATTDEF" | "속성정의" | "속성" => Box::new(AttDefCmd::default()),
        "WIPEOUT" | "WO" | "가림" | "가림영역" => Box::new(WipeoutCmd::default()),
        "TOL" | "TOLERANCE" | "공차" | "기하공차" => Box::new(ToleranceCmd::default()),
        "BASE" | "기준점" => Box::new(BaseCmd),
        "IMAGE" | "IMAGEATTACH" | "IAT" | "IM" | "이미지" => Box::new(ImageCmd::default()),
        "I" | "INSERT" | "삽입" => Box::new(InsertCmd::default()),
        "X" | "EXPLODE" | "분해" => Box::new(ExplodeCmd),
        "BE" | "BEDIT" | "블록편집" => Box::new(BEditCmd),
        "BC" | "BCLOSE" | "블록닫기" => Box::new(BCloseCmd),
        "TR" | "TRIM" | "자르기" => Box::new(TrimCmd::new(false)),
        "EX" | "EXTEND" | "연장" => Box::new(TrimCmd::new(true)),
        "F" | "FILLET" | "모깎기" => Box::new(CornerCmd::new(false)),
        "CHA" | "CHAMFER" | "모따기" => Box::new(CornerCmd::new(true)),
        "DT" | "TEXT" | "DTEXT" | "T" | "MT" | "MTEXT" | "문자" | "글자" => Box::new(TextCmd::default()),
        _ => return None,
    })
}
