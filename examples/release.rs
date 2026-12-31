//! Builds the program and describes it for the update. A release on GitHub needs both files, which are then in the folder
//! `target/publish`: `cargo run --release --example release`

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

use capscribe::update::Release;
use serde_json::Value;

const LICENSES: &str = "assets/licenses.txt";
const TARGET: &str = "x86_64-pc-windows-msvc";

fn main() {
    env::set_current_dir(env!("CARGO_MANIFEST_DIR")).unwrap();
    let licenses = licenses();
    if fs::read_to_string(LICENSES).is_ok_and(|old| old == licenses) {
        println!("{LICENSES} is up to date");
    } else {
        fs::write(LICENSES, licenses).unwrap();
        println!("{LICENSES} has changed, commit it");
    }
    // Otherwise the description could be of a new version, but the program next to it still an old one.
    cargo(&["build", "--release"]);
    let example = env::current_exe().unwrap();
    let release = example.ancestors().nth(2).unwrap(); // this program is in "examples"
    let target = release.parent().unwrap();
    let program = fs::read(release.join("capscribe.exe")).unwrap();
    let has = |text: &str| program.windows(text.len()).any(|part| part.eq_ignore_ascii_case(text.as_bytes()));
    // It is there if something has replaced the flags in .cargo/config.toml, for example RUSTFLAGS.
    assert!(!has("VCRUNTIME140"), "the program needs a library that Windows may not have");
    let mut paths = vec![env::home_dir().unwrap(), env::current_dir().unwrap(), target.to_owned()];
    paths.extend(env::var_os("CARGO_HOME").map(PathBuf::from));
    assert!(!paths.iter().any(|path| has(path.to_str().unwrap())), "the program contains paths of this computer");
    let description = serde_json::to_string_pretty(&Release::of(&program)).unwrap();
    // Every other build overwrites the program in its usual place.
    let publish = target.join("publish");
    fs::create_dir_all(&publish).unwrap();
    fs::write(publish.join("capscribe.exe"), &program).unwrap();
    fs::write(publish.join("update.json"), &description).unwrap();
    println!("{description}");
    println!("{}", publish.display());
}

/// What it has printed.
fn cargo(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO")).args(args).stderr(Stdio::inherit()).output().unwrap();
    assert!(output.status.success(), "cargo {} has failed", args.join(" "));
    String::from_utf8(output.stdout).unwrap()
}

/// The licences of the program and of everything that is linked into it, each text once.
fn licenses() -> String {
    // Without the libraries that only work during the build.
    let tree = cargo(&["tree", "--target", TARGET, "-e", "normal,no-proc-macro", "--prefix", "none", "-f", "{p}"]);
    let linked: Vec<_> = tree.lines().map(|line| line.split(' ').take(2).collect::<Vec<_>>().join(" ")).collect();
    let metadata = cargo(&["metadata", "--format-version", "1", "--filter-platform", TARGET]);
    let metadata: Value = serde_json::from_str(&metadata).unwrap();

    let mut texts = Texts::new();
    add(&mut texts, &["Silero VAD"], Path::new("third_party/LICENSE-Silero.txt"));
    // Their notices about other authors are only in the source code, so Cargo does not know of them.
    let with_notices = ["accesskit", "accesskit_consumer", "accesskit_windows", "color_quant", "cursor-icon", "resvg", "winit"];
    add(&mut texts, &with_notices, Path::new("third_party/NOTICES.txt"));
    for package in metadata["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        if !linked.contains(&format!("{name} v{}", package["version"].as_str().unwrap())) {
            continue;
        }
        let license = package["license"].as_str().unwrap();
        let folder = Path::new(package["manifest_path"].as_str().unwrap()).parent().unwrap();
        let ours = format!("third_party/LICENSE-{name}.txt"); // for a library that comes without it
        // Parts of the standard library are under the same licences as these.
        let is_like_std = ["tinyasr", "libm", "icu_properties"].contains(&name);
        let names = if is_like_std { &[name, "Rust standard library"][..] } else { &[name] };
        // Where there is a choice, Apache 2.0: one text is enough for all, because it does not ask for the names of the
        // authors.
        if license.contains("GPL-3.0") {
            add(&mut texts, names, Path::new("LICENSE"));
        } else if license.contains("Apache-2.0") && !license.contains(" AND ") {
            add(&mut texts, names, Path::new("third_party/tinyasr/LICENSE"));
            files(folder, "NOTICE").iter().for_each(|notice| add(&mut texts, names, notice));
        } else if Path::new(&ours).exists() {
            add(&mut texts, names, Path::new(&ours));
        } else {
            let own = files(folder, "LICENSE");
            assert!(!own.is_empty(), "no licence in {}", folder.display());
            own.iter().for_each(|text| add(&mut texts, names, text));
        }
    }

    let mut texts: Vec<_> = texts.into_values().collect();
    texts.sort_by_key(|(text, _)| text.len()); // the long ones, which everybody knows, at the end
    let mut all = format!(
        "Capscribe, {}\n\
        License: GPL-3.0-or-later\n\
        Inspired by “Диктатор” by rublisha, https://github.com/rublisha/diktator, and began as its rewrite in Rust.\n\n\
        Below are the licenses of Capscribe and of everything it contains.\n",
        env!("CARGO_PKG_REPOSITORY"),
    );
    for (text, names) in texts {
        let names: Vec<_> = names.into_iter().collect();
        all += &format!("\n{}\n{}\n\n{text}\n", "=".repeat(80), names.join(", "));
    }
    all
}

/// The texts and what each is for. The key is the text without its line breaks: they may be in different places.
type Texts = BTreeMap<String, (String, BTreeSet<String>)>;

fn add(texts: &mut Texts, names: &[&str], file: &Path) {
    let text = fs::read_to_string(file).unwrap().replace('\r', "");
    let key = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (_, known) = texts.entry(key).or_insert_with(|| (text.trim_matches('\n').to_owned(), BTreeSet::new()));
    known.extend(names.iter().map(|&name| name.to_owned()));
}

/// Those in the folder that begin like this.
fn files(folder: &Path, start: &str) -> Vec<PathBuf> {
    let files = fs::read_dir(folder).unwrap().map(|file| file.unwrap().path());
    let mut files: Vec<_> =
        files.filter(|path| path.is_file() && path.file_name().unwrap().to_string_lossy().to_uppercase().starts_with(start)).collect();
    files.sort();
    files
}
