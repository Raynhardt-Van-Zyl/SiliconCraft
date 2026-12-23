use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::test_font;

struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("siliconcraft-desktop-fonts-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn file(&self, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        let path = self.0.join(name);
        fs::write(&path, bytes)?;
        Ok(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn the_first_usable_font_of_the_system_is_taken() -> Outcome {
    let folder = Folder::new()?;
    let whole = test_font::complete();
    let missing = folder.0.join("missing.ttf");
    let text = folder.file("text.ttf", b"this is not a font")?;
    let cut = folder.file("cut.ttf", &whole[..whole.len() / 2])?;
    let empty = folder.file("empty.ttf", b"")?;
    let no_digits = folder.file("no_digits.ttf", &test_font::boxes((' '..='~').filter(|character| !character.is_ascii_digit())))?;
    let good = folder.file("good.ttf", &whole)?;
    let later = folder.file("later.ttf", &[&whole[..], &[0; 4]].concat())?;
    let bad = [missing, text, cut, empty, no_digits];

    let fonts = choose(None, &[&bad[..], &[good, later.clone()]].concat())?;
    let bytes = |fonts: &FontDefinitions| fonts.font_data[NAME].font.as_ref().as_ref().to_vec();
    assert!(bytes(&fonts) == whole);
    assert_eq!(fonts.families.len(), 2);

    let chosen = choose(Some(&later), &bad)?;
    assert_eq!(bytes(&chosen).len(), whole.len() + 4);

    let refusal = choose(None, &bad).err().map(|refusal| refusal.to_string()).unwrap_or_default();
    for part in ["missing.ttf", "text.ttf (not a font", "cut.ttf", "empty.ttf", "no_digits.ttf (not a font with the letter '0')", "--font"] {
        assert!(refusal.contains(part), "{part}: {refusal}");
    }
    Ok(())
}

#[test]
fn a_chosen_font_is_not_replaced_by_another_one() -> Outcome {
    let folder = Folder::new()?;
    let good = folder.file("good.ttf", &test_font::complete())?;
    let chosen = folder.0.join("mine.ttf");
    let refusal = choose(Some(&chosen), &[good]).err().map(|refusal| refusal.to_string()).unwrap_or_default();
    assert!(refusal.contains("mine.ttf") && !refusal.contains("good.ttf"), "{refusal}");
    Ok(())
}

#[test]
fn a_system_has_fonts_to_try() {
    let fonts = system_fonts();
    assert!(fonts.len() >= 3);
    assert!(fonts.iter().all(|file| file.is_absolute() && file.extension().is_some()));
    assert!(choose(None, &[]).is_err());
}
