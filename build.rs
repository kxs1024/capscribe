use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::{env, fs};

use flate2::Compression;
use flate2::write::GzEncoder;
use rspolib::TranslatedEntry;
use slint_build::{CompilerConfiguration, DefaultTranslationContext, EmbedResourcesKind};

fn main() {
    let config = CompilerConfiguration::new()
        .embed_resources(EmbedResourcesKind::EmbedFiles)
        .with_bundled_translations("lang")
        .with_default_translation_context(DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).unwrap();

    // Slint takes the texts of the window out of the same files.
    println!("cargo:rerun-if-changed=lang");
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("languages.rs"), languages()).unwrap();

    println!("cargo:rerun-if-changed=assets/licenses.txt");
    let file = fs::File::create(Path::new(&env::var("OUT_DIR").unwrap()).join("licenses.txt.gz")).unwrap();
    let mut gz = GzEncoder::new(file, Compression::best());
    gz.write_all(&fs::read("assets/licenses.txt").unwrap()).unwrap();
    gz.finish().unwrap();

    // What Explorer and Task Manager show. The version comes from Cargo.toml.
    println!("cargo:rerun-if-changed=assets/capscribe.ico");
    winresource::WindowsResource::new()
        .set_icon("assets/capscribe.ico")
        .set("FileDescription", "Capscribe")
        .set("ProductName", "Capscribe")
        .set("OriginalFilename", "capscribe.exe")
        .compile()
        .unwrap();
}

/// The table for `src/language.rs`: English, which needs no translation, and every language in `lang/`.
fn languages() -> String {
    let mut folders: Vec<_> = fs::read_dir("lang").unwrap().map(|folder| folder.unwrap().path()).collect();
    folders.sort();
    let mut table = String::from("pub static LANGUAGES: &[Language] = &[\n");
    table.push_str("Language { code: \"en\", name: \"English\", texts: &[] },\n");
    for folder in folders {
        let path = folder.join("LC_MESSAGES/capscribe.po");
        let file = rspolib::pofile(path.as_path()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let name = file.metadata.get("X-Language-Name").unwrap_or_else(|| panic!("no name in {}", path.display()));
        // The same entries as Slint takes: not those a translator still has to check.
        let mut texts: Vec<_> = file
            .entries
            .iter()
            .filter(|entry| entry.translated())
            .map(|entry| (&entry.msgid, entry.msgstr.as_deref().unwrap_or_default()))
            .collect();
        texts.sort();
        let code = folder.file_name().unwrap().to_str().unwrap();
        writeln!(table, "Language {{ code: {code:?}, name: {name:?}, texts: &{texts:?} }},").unwrap();
    }
    table + "];\n"
}
