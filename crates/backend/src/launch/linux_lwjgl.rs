//! LWJGL 2 links JAWT_GetAWT against Java 8's private symbol version. Newer Mojang
//! runtimes export the function without a version, but still have version tables,
//! so glibc rejects the library before even resolving the function.
use object::{LittleEndian, elf, read::elf::FileHeader};

/// Find the flags of just this requirement in the extracted Linux native.
fn jawt_flags(data: &[u8]) -> Option<usize> {
    let endian = LittleEndian;
    let header = elf::FileHeader64::<LittleEndian>::parse(data).ok()?;
    let sections = header.sections(endian, data).ok()?;
    let (mut needs, link) = sections.gnu_verneed(endian, data).ok()??;
    let strings = sections.strings(endian, data, link).ok()?;
    while let Some((need, mut versions)) = needs.next().ok()? {
        if need.file(endian, strings).ok()? != b"libjawt.so" {
            continue;
        }
        while let Some(version) = versions.next().ok()? {
            if version.name(endian, strings).ok()? == b"SUNWprivate_1.1" {
                return Some(std::ptr::addr_of!(version.vna_flags) as usize - data.as_ptr() as usize);
            }
        }
    }
    None
}

pub(super) fn extract(mut reader: impl std::io::Read, mut output: impl std::io::Write) -> std::io::Result<()> {
    let mut data = Vec::new();
    reader.read_to_end(&mut data)?;
    if let Some(offset) = jawt_flags(&data) {
        data[offset] |= elf::VER_FLG_WEAK as u8;
    }
    output.write_all(&data)
}
