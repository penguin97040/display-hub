//! The imported templates kept on this computer, and reading a template file someone chose.
//!
//! They live in `templates/` beside `manager.json`, one file each, named from the template's id.
//! A saved file gets no more trust than one just chosen: it is checked again on every load.

use std::io::Read;
use std::path::{Path, PathBuf};

use hub_core::model::valid_template_id;
use hub_templates::{quoted, Imported, Refusal, Template, MAX_TEMPLATE_BYTES, MAX_TEMPLATE_PAGES};

use crate::guidance::size_text;
use crate::settings;

const FOLDER: &str = "templates";
/// The most saved files looked at.
const MAX_SAVED: usize = 200;
/// The most of a file's name, and of a reason, that is shown.
const SHOWN_NAME: usize = 40;
const SHOWN_WHY: usize = 300;

/// What was in the folder of imported templates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub templates: Vec<Template>,
    pub left_out: Vec<LeftOut>,
}

/// A saved template that can't be used any more. Both have been through [`hub_templates::quoted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    pub file: String,
    pub why: String,
}

/// Why a chosen file wasn't taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadRefusal {
    CantOpen,
    Refused(Refusal),
}

/// The name a template is kept under, made from its id alone: `t-weather_1.json`. The `t-` keeps
/// clear of names Windows reserves, such as `con`, and no id holds a `_`, so no two ids share one.
fn file_name(id: &str) -> Option<String> {
    valid_template_id(id).then(|| format!("t-{}.json", id.replace('/', "_")))
}

/// Reads the imported templates kept in the settings folder `dir`. Nothing is ever deleted.
pub fn load(dir: &Path) -> Saved {
    let mut saved = Saved::default();
    let entries = match std::fs::read_dir(dir.join(FOLDER)) {
        Ok(e) => e,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                saved.left_out(FOLDER, "The app couldn't open the folder of saved templates.");
            }
            return saved;
        }
    };
    // Links and folders are skipped, as is anything a template wouldn't be saved as.
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for path in files.into_iter().take(MAX_SAVED) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match read_file(&path) {
            Ok(Imported { template, .. }) if file_name(&template.id).as_deref() == Some(&*name) => {
                saved.templates.push(template);
            }
            Ok(Imported { template, .. }) => saved.left_out(
                &name,
                &format!(
                    "Its file name doesn't match the template inside it ({}).",
                    template.id
                ),
            ),
            Err(e) => saved.left_out(&name, &why(&e)),
        }
    }
    saved
}

impl Saved {
    fn left_out(&mut self, file: &str, why: &str) {
        self.left_out.push(LeftOut {
            file: quoted(file, SHOWN_NAME),
            why: quoted(why, SHOWN_WHY),
        });
    }
}

/// Why a saved file can't be used, in words.
fn why(refusal: &ReadRefusal) -> String {
    let ReadRefusal::Refused(refusal) = refusal else {
        return "The app couldn't open it.".into();
    };
    match refusal {
        Refusal::TooBig { bytes } => format!(
            "It is {}; the most a template can be is {}.",
            size_text(*bytes),
            size_text(MAX_TEMPLATE_BYTES as u64)
        ),
        Refusal::NotATemplate => "It isn't a template file.".into(),
        Refusal::NewerFormat => "It was made for a newer version of Display Hub.".into(),
        Refusal::Hidden(at) => format!("It has hidden characters in its text: {at}"),
        Refusal::BuiltInId(id) => format!("It uses the name of one that comes with Display Hub ({id})."),
        Refusal::TooManyPages(n) => format!("It makes {n} pages. The most is {MAX_TEMPLATE_PAGES}."),
        Refusal::UnknownKind(kind) => format!("It has a kind of page this app doesn't know ({kind})."),
        Refusal::Mistake(detail) => format!("It has a mistake in it: {detail}"),
    }
}

/// Keeps an imported template, in place of any with its id. A setup command is never written.
pub fn save(dir: &Path, t: &Template) -> Result<(), String> {
    let name = file_name(&t.id).ok_or("the template's id can't be used as a name")?;
    let body = serde_json::to_vec(&Template {
        setup: None,
        ..t.clone()
    })
    .map_err(|e| e.to_string())?;
    // Writing out every default can make it longer than the file it came from.
    if body.len() > MAX_TEMPLATE_BYTES {
        return Err("the template is too big to keep".into());
    }
    let folder = dir.join(FOLDER);
    let fail = |e: std::io::Error| format!("couldn't save the template in {}: {e}", folder.display());
    std::fs::create_dir_all(&folder).map_err(fail)?;
    let tmp = folder.join(format!("{name}.tmp"));
    settings::write_then_rename(&settings::owner_only(), &tmp, &folder.join(name), &body).map_err(fail)
}

/// Removes the imported template with this id. One that is already gone is no error.
pub fn remove(dir: &Path, id: &str) -> Result<(), String> {
    let name = file_name(id).ok_or("the template's id can't be used as a name")?;
    let path = dir.join(FOLDER).join(name);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("couldn't remove {}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

/// The start of a file: one byte more than a template may be, so that a longer one shows.
fn read_start(from: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(MAX_TEMPLATE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Reads and checks a template file. Only a plain file is opened: not a link, folder or device.
pub fn read_file(path: &Path) -> Result<Imported, ReadRefusal> {
    let cant = |_: std::io::Error| ReadRefusal::CantOpen;
    if !std::fs::symlink_metadata(path).map_err(cant)?.is_file() {
        return Err(ReadRefusal::CantOpen);
    }
    let file = std::fs::File::open(path).map_err(cant)?;
    let meta = file.metadata().map_err(cant)?;
    if !meta.is_file() {
        return Err(ReadRefusal::CantOpen);
    }
    // Refused by the size the system gives, without reading any of it.
    if meta.len() > MAX_TEMPLATE_BYTES as u64 {
        return Err(ReadRefusal::Refused(Refusal::TooBig { bytes: meta.len() }));
    }
    let bytes = read_start(file).map_err(cant)?;
    hub_templates::import(&bytes).map_err(ReadRefusal::Refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(id: &str, name: &str) -> Template {
        Template::parse(
            &serde_json::json!({
                "format": 1,
                "id": id,
                "name": name,
                "description": "A number you fill in.",
                "setup": { "help": "Run it on the Pi.", "command": "run-the-secret-helper" },
                "pages": [{ "title": "Tank", "kind": "big_number", "source": "manual" }]
            })
            .to_string(),
        )
        .unwrap()
    }

    /// The template as it comes back: without its setup.
    fn kept(id: &str, name: &str) -> Template {
        Template {
            setup: None,
            ..template(id, name)
        }
    }

    fn saved_file(dir: &Path, name: &str) -> PathBuf {
        dir.join(FOLDER).join(name)
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir.join(FOLDER))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_saved_file_has_no_setup() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        let bytes = std::fs::read(saved_file(dir.path(), "t-weather_1.json")).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        for never in ["setup", "Run it on the Pi", "run-the-secret-helper"] {
            assert!(!text.contains(never), "{never}: {text}");
        }
        assert!(text.contains("Weather"));
    }

    #[test]
    fn the_saved_name_comes_from_the_id() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("con/1", "../../Elsewhere")).unwrap();
        save(dir.path(), &template("a.b-c/12", "Weather")).unwrap();
        assert_eq!(files(dir.path()), ["t-a.b-c_12.json", "t-con_1.json"]);
        // An id that isn't one never becomes a path.
        for id in ["../out/1", "a/../1", "a\\b/1", "a_b/1", "weather"] {
            let t = Template {
                id: id.into(),
                ..kept("weather/1", "Weather")
            };
            assert!(save(dir.path(), &t).is_err(), "{id}");
            assert!(remove(dir.path(), id).is_err(), "{id}");
        }
        assert_eq!(files(dir.path()).len(), 2);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn save_load_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Saved::default());
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        save(dir.path(), &template("tank/1", "Tank")).unwrap();
        // The same id takes the old one's place.
        save(dir.path(), &template("weather/1", "Weather now")).unwrap();
        let saved = load(dir.path());
        assert_eq!(saved.left_out, []);
        assert_eq!(
            saved.templates,
            [kept("tank/1", "Tank"), kept("weather/1", "Weather now")]
        );
        remove(dir.path(), "tank/1").unwrap();
        remove(dir.path(), "tank/1").unwrap();
        assert_eq!(files(dir.path()), ["t-weather_1.json"]);
        assert_eq!(load(dir.path()).templates, [kept("weather/1", "Weather now")]);
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        let path = saved_file(dir.path(), "t-weather_1.json");
        let before = std::fs::read(&path).unwrap();
        // A folder where the temporary file goes, so that it can't be written.
        std::fs::create_dir(saved_file(dir.path(), "t-weather_1.json.tmp")).unwrap();
        assert!(save(dir.path(), &template("weather/1", "Other")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn only_the_first_16_kb_is_ever_read() {
        /// A file that never ends, counting what was taken from it.
        struct Endless<'a>(&'a mut usize);
        impl Read for Endless<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                buf.fill(b' ');
                *self.0 += buf.len();
                Ok(buf.len())
            }
        }
        let mut taken = 0;
        let bytes = read_start(Endless(&mut taken)).unwrap();
        assert_eq!((bytes.len(), taken), (16 * 1024 + 1, 16 * 1024 + 1));

        // A bigger file is refused by its real size.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.json");
        std::fs::write(&path, vec![b' '; 48 * 1024]).unwrap();
        assert_eq!(
            read_file(&path),
            Err(ReadRefusal::Refused(Refusal::TooBig { bytes: 48 * 1024 }))
        );
    }

    #[test]
    fn only_a_plain_file_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_file(dir.path()), Err(ReadRefusal::CantOpen));
        assert_eq!(
            read_file(&dir.path().join("gone.json")),
            Err(ReadRefusal::CantOpen)
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_neither_read_nor_loaded() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        let real = dir.path().join("real.json");
        std::fs::rename(saved_file(dir.path(), "t-weather_1.json"), &real).unwrap();
        let link = saved_file(dir.path(), "t-weather_1.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(read_file(&link), Err(ReadRefusal::CantOpen));
        assert_eq!(load(dir.path()), Saved::default());
    }

    #[cfg(unix)]
    #[test]
    fn saved_templates_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        let meta = std::fs::metadata(saved_file(dir.path(), "t-weather_1.json")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_saved_file_changed_by_hand_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        save(dir.path(), &template("tank/1", "Tank")).unwrap();
        let path = saved_file(dir.path(), "t-weather_1.json");
        let text = std::fs::read_to_string(&path).unwrap();
        for changed in [
            text.replace("weather/1", "meter/1"),
            text.replace("weather/1", "other/1"),
            text.replace("Weather", "Wea\u{202e}ther"),
            text.replace("big_number", "gauge"),
        ] {
            std::fs::write(&path, &changed).unwrap();
            let saved = load(dir.path());
            assert_eq!(saved.templates, [kept("tank/1", "Tank")], "{changed}");
            assert_eq!(saved.left_out.len(), 1, "{changed}");
            assert_eq!(saved.left_out[0].file, "t-weather_1.json");
            assert!(!saved.left_out[0].why.contains('\u{202e}'));
            assert!(path.exists(), "never deleted");
        }
    }

    #[test]
    fn bad_saved_files_are_left_out_with_a_reason_while_the_rest_load() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &template("tank/1", "Tank")).unwrap();
        save(dir.path(), &template("weather/1", "Weather")).unwrap();
        let good = std::fs::read(saved_file(dir.path(), "t-weather_1.json")).unwrap();
        let write = |name: &str, bytes: &[u8]| std::fs::write(saved_file(dir.path(), name), bytes).unwrap();
        write("t-damaged_1.json", b"{\"id\":");
        write("t-huge_1.json", &vec![b' '; 17 * 1024]);
        write("renamed.json", &good);
        write("t-a-very-long-name-that-someone-typed-in-by-hand_1.json", b"[1]");
        // Neither a file that isn't JSON by name nor a folder is looked at.
        write("notes.txt", b"mine");
        std::fs::create_dir(saved_file(dir.path(), "t-folder_1.json")).unwrap();

        let saved = load(dir.path());
        assert_eq!(
            saved.templates,
            [kept("tank/1", "Tank"), kept("weather/1", "Weather")]
        );
        let names: Vec<&str> = saved.left_out.iter().map(|l| l.file.as_str()).collect();
        assert_eq!(names.len(), 4, "{names:?}");
        assert_eq!(
            &names[..2],
            ["renamed.json", "t-a-very-long-name-that-someone-typed-i…"]
        );
        assert_eq!(&names[2..], ["t-damaged_1.json", "t-huge_1.json"]);
        for l in &saved.left_out {
            assert!(!l.why.is_empty() && l.why.chars().count() <= 300, "{l:?}");
        }
        assert!(saved.left_out[0].why.contains("weather/1"), "{saved:?}");
        assert!(saved.left_out[3].why.contains("17 KB"), "{saved:?}");
        assert_eq!(files(dir.path()).len(), 8, "nothing is deleted");
    }

    #[test]
    fn loading_stops_at_200_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(FOLDER)).unwrap();
        for i in 0..201 {
            std::fs::write(saved_file(dir.path(), &format!("{i}.json")), "x").unwrap();
        }
        assert_eq!(load(dir.path()).left_out.len(), 200);
    }
}
