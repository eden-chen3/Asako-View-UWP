//! JSON bridge to `asakoview-core::annotation::Notebook` for the UWP PDF reader.
//!
//! The TOML sidecar remains the single source of truth and is shared with the
//! desktop AsakoView reader. The FFI only reads/writes a book's `LocalMark`
//! list; native PDF objects are never modified by this bridge.
//!
//! 1.9.0 adds `Color::Custom([r,g,b])` and per-book `Notebook.layers`. The
//! layer is the desktop's native-PDF write-back bookkeeping: UWP never writes
//! native annotations, so a local edit must keep the layer's key/pages and mark
//! it dirty so the desktop can resynchronize the changed pages later.

use anyhow::Context;
use asakoview_core::annotation::{LocalMark, Notebook};
use std::path::Path;

pub fn load_book_json(path: &Path, book_key: &str) -> anyhow::Result<Vec<u8>> {
    let notebook = Notebook::load(path)?;
    let marks = notebook
        .books
        .get(Path::new(book_key))
        .cloned()
        .unwrap_or_default();
    Ok(serde_json::to_vec(&marks)?)
}

pub fn save_book_json(path: &Path, book_key: &str, marks_json: &str) -> anyhow::Result<()> {
    let marks: Vec<LocalMark> = serde_json::from_str(marks_json).context("标注 JSON 格式无效")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let key = Path::new(book_key);
    let mut notebook = Notebook::load(path)?;
    let old_marks = notebook.books.get(key).cloned().unwrap_or_default();
    let changed = if marks.is_empty() {
        !old_marks.is_empty()
    } else {
        old_marks != marks
    };
    let affected_pages: Vec<usize> = old_marks
        .iter()
        .chain(marks.iter())
        .map(|mark| mark.annotation.page)
        .collect();
    if marks.is_empty() {
        notebook.books.remove(key);
    } else {
        notebook.books.insert(book_key.into(), marks);
    }
    if changed && let Some(layer) = notebook.layers.get_mut(key) {
        layer.dirty = true;
        layer.pages.extend(affected_pages);
    }
    notebook.save(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use asakoview_core::TextRect;
    use asakoview_core::annotation::{Annotation, Color, Mark};
    use std::path::PathBuf;

    fn sample() -> Vec<LocalMark> {
        vec![
            LocalMark {
                annotation: Annotation {
                    id: 7,
                    page: 2,
                    color: Color::Amber,
                    mark: Mark::Highlight(vec![TextRect {
                        x: 10.0,
                        y: 20.0,
                        width: 30.0,
                        height: 12.0,
                    }]),
                },
                excerpt: "高亮摘录".into(),
            },
            LocalMark {
                annotation: Annotation {
                    id: 8,
                    page: 2,
                    color: Color::Sky,
                    mark: Mark::Note {
                        position: (40.0, 50.0),
                        text: "备注".into(),
                    },
                },
                excerpt: String::new(),
            },
        ]
    }

    #[test]
    fn round_trip_and_preserve_other_books() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("annotations").join("notebook.toml");
        let json = serde_json::to_string(&sample())?;
        save_book_json(&path, r"C:\Books\a.pdf", &json)?;
        save_book_json(
            &path,
            r"C:\Books\b.pdf",
            &serde_json::to_string(&sample()[..1])?,
        )?;
        let loaded: serde_json::Value =
            serde_json::from_slice(&load_book_json(&path, r"C:\Books\a.pdf")?)?;
        assert_eq!(loaded.as_array().unwrap().len(), 2);
        assert_eq!(loaded[0]["excerpt"], "高亮摘录");
        // Updating one book must not erase another book's mark list.
        save_book_json(&path, r"C:\Books\a.pdf", "[]")?;
        let other: serde_json::Value =
            serde_json::from_slice(&load_book_json(&path, r"C:\Books\b.pdf")?)?;
        assert_eq!(other.as_array().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn custom_color_round_trips_through_json_bridge() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("annotations").join("notebook.toml");
        let mut marks = sample();
        marks[0].annotation.color = Color::Custom([0x12, 0x34, 0x56]);
        let json = serde_json::to_string(&marks)?;
        save_book_json(&path, r"C:\Books\c.pdf", &json)?;

        let loaded = load_book_json(&path, r"C:\Books\c.pdf")?;
        assert_eq!(serde_json::from_slice::<Vec<LocalMark>>(&loaded)?, marks);
        let raw: serde_json::Value = serde_json::from_slice(&loaded)?;
        assert_eq!(
            raw[0]["annotation"]["color"]["Custom"],
            serde_json::json!([18, 52, 86])
        );
        Ok(())
    }

    #[test]
    fn local_edits_mark_desktop_layer_dirty_and_keep_ownership() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("annotations").join("notebook.toml");
        let book = PathBuf::from(r"C:\Books\layered.pdf");
        let original = sample();
        let mut notebook = Notebook::default();
        notebook.books.insert(book.clone(), original.clone());
        let mut layer = asakoview_core::annotation::NativeLayer::default();
        layer.key = "desktop-layer".into();
        layer.dirty = false;
        layer.pages.insert(1);
        notebook.layers.insert(book.clone(), layer);
        notebook.save(&path)?;

        // Unchanged marks must leave the layer untouched.
        save_book_json(
            &path,
            r"C:\Books\layered.pdf",
            &serde_json::to_string(&original)?,
        )?;
        let unchanged = Notebook::load(&path)?;
        let layer = unchanged.layers.get(&book).context("layer must be kept")?;
        assert!(!layer.dirty);
        assert_eq!(layer.key, "desktop-layer");
        assert_eq!(layer.pages.iter().copied().collect::<Vec<_>>(), vec![1]);

        // A real edit keeps the layer identity and marks all affected pages dirty.
        let mut changed = sample();
        changed[0].annotation.page = 4;
        changed[0].annotation.color = Color::Custom([12, 34, 56]);
        save_book_json(
            &path,
            r"C:\Books\layered.pdf",
            &serde_json::to_string(&changed)?,
        )?;
        let edited = Notebook::load(&path)?;
        let layer = edited.layers.get(&book).context("layer must be kept")?;
        assert!(layer.dirty);
        assert_eq!(layer.key, "desktop-layer");
        assert!(layer.pages.contains(&1));
        assert!(layer.pages.contains(&2));
        assert!(layer.pages.contains(&4));
        assert_eq!(edited.books.get(&book), Some(&changed));
        Ok(())
    }
}
