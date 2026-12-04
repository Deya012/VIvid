//! A self-contained PE with one Windows x64 function. Only this image is executed.
#[cfg(any(test, all(target_os = "android", target_arch = "x86_64")))]
fn image() -> Vec<u8> {
    let mut pe = vec![0; 1024];
    let nt = 64;
    let opt = nt + 24;
    let section = opt + 240;
    pe[..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&(nt as u32).to_le_bytes());
    pe[nt..nt + 4].copy_from_slice(b"PE\0\0");
    for (at, value) in [
        (nt + 4, victory_pe::MACHINE_AMD64),
        (nt + 6, 1),
        (nt + 20, 240),
        (nt + 22, 0x23),
        (opt, 0x20b),
        (opt + 68, 3),
    ] {
        pe[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    pe[opt + 24..opt + 32].copy_from_slice(&0x180000000u64.to_le_bytes());
    for (at, value) in [
        (opt + 16, 4096u32),
        (opt + 32, 4096),
        (opt + 36, 512),
        (opt + 56, 8192),
        (opt + 60, 512),
        (opt + 108, 16),
        (section + 8, 16),
        (section + 12, 4096),
        (section + 16, 512),
        (section + 20, 512),
        (section + 36, 0x60000020),
    ] {
        pe[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    pe[section..section + 5].copy_from_slice(b".text");
    // lea eax,[rcx+rdx]; add eax,r8d; add eax,r9d; ret
    let code = [0x8d, 0x04, 0x11, 0x44, 0x01, 0xc0, 0x44, 0x01, 0xc8, 0xc3];
    pe[512..512 + code.len()].copy_from_slice(&code);
    pe
}

#[cfg(all(target_os = "android", target_arch = "x86_64"))]
pub fn run() -> anyhow::Result<()> {
    use victory_loader::native::NativeImage;
    let mapped = NativeImage::map(&image(), None)?;
    let result = (|| -> anyhow::Result<u32> {
        mapped.finalize()?;
        let entry = mapped
            .entry()
            .ok_or_else(|| anyhow::anyhow!("missing probe entry"))?;
        // SAFETY: the PE above contains this exact function and calling convention.
        let add: unsafe extern "win64" fn(u32, u32, u32, u32) -> u32 =
            unsafe { std::mem::transmute(entry) };
        // SAFETY: the mapping is executable and lives until after the return.
        Ok(unsafe { add(3, 7, 13, 19) })
    })();
    // SAFETY: the fixed probe returns synchronously and retains no pointers.
    unsafe { mapped.unmap() };
    let value = result?;
    anyhow::ensure!(value == 42, "expected 42, received {value}");
    println!("x86-64 PE entry returned {value}");
    Ok(())
}

#[cfg(not(all(target_os = "android", target_arch = "x86_64")))]
pub fn run() -> anyhow::Result<()> {
    anyhow::bail!("the CPU probe requires the x86-64 Android host")
}

#[cfg(test)]
mod tests {
    #[test]
    fn probe_entry_points_into_the_file() {
        let pe = super::image();
        let info = victory_pe::ImageInfo::parse(&pe).unwrap();
        assert_eq!(info.rva_to_file_offset(info.entry_rva), Some(512));
        assert!(info.imports.is_empty() && info.tls.is_none());
    }
}
