//! Reading and writing files: DXF (R12, R2000), DWG, and what they carry
//! inside (ACIS solids, OLE objects, Windows metafiles, proxy objects).

pub mod acis;
pub mod dwg;
pub mod dxf;
pub mod dxf_r2000;
pub mod dxf_write;
pub mod metafile;
pub mod ole;
pub mod proxy;
