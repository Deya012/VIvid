use std::io::{self, Read};

use anyhow::{Result, bail, ensure};
use victory_pe::ImageInfo;

mod probe;

fn inspect(input: impl Read) -> Result<()> {
    const MAX_FILE: u64 = 256 * 1024 * 1024;
    let mut bytes = Vec::new();
    input.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "inspection limit is 256 MiB"
    );
    let image = ImageInfo::parse(&bytes)?;
    println!("x86-64 PE32+ · {}", image.subsystem_name());
    println!("Image size   {} bytes", image.size_of_image);
    println!("Entry RVA    {:#x}", image.entry_rva);
    println!("Sections     {}", image.sections.len());
    println!(
        "Imports      {} from {} modules",
        image.import_count(),
        image.imports.len()
    );
    println!("Exports      {}", image.exports.len());
    Ok(())
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("inspect") => inspect(io::stdin().lock()),
        Some("probe") => probe::run(),
        _ => bail!("use 'probe' or pipe a PE file into 'inspect'"),
    }
}
