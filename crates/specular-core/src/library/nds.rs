//! What Specular reads from a Nintendo DS ROM itself.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Whether the start of the ARM9 program (its "secure area") is still encrypted, as on the
/// cartridge and in No-Intro's dumps: decrypting it takes a key from the console's own BIOS. Most
/// other dumps have it decrypted, and homebrew has no secure area. False for a zip (its ROM isn't
/// unpacked to look, so the core refuses such a game itself) and a file that can't be read. The
/// test is melonDS DS's own.
pub fn encrypted(rom: &Path) -> bool {
    /// What a dumper writes at the start of a secure area it has decrypted. Where decrypting
    /// failed, the area is full of it, so it is at 0x10 too.
    const DECRYPTED: u32 = 0xe7ff_deff;
    let read = || -> io::Result<bool> {
        let mut f = File::open(rom)?;
        let mut word = |at: u32| -> io::Result<u32> {
            let mut b = [0; 4];
            f.seek(SeekFrom::Start(at.into()))?;
            f.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b))
        };
        let (code, arm9) = (word(0x0c)?, word(0x20)?);
        // "####" is homebrew's game code.
        let homebrew = arm9 < 0x4000 || code == u32::from_le_bytes(*b"####");
        Ok(!homebrew && !(word(arm9)? == DECRYPTED && word(arm9.saturating_add(0x10))? != DECRYPTED))
    };
    !super::extension(rom).is_some_and(|e| e == "zip") && read().unwrap_or(false)
}
