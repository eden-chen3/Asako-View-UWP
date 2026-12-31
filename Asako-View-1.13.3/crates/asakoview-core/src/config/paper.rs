//! 文档和图片共用实体，选择各自作为一个可继承的字符串叶子。
use super::*;
use serde::{Deserializer, Serializer};
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum PaperId {
    White,
    Dark,
    Xuan,
    Green,
    User(u128),
}
impl PaperId {
    pub const BUILTIN: [Self; 4] = [Self::White, Self::Dark, Self::Xuan, Self::Green];
    pub fn fresh() -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Self::User(
            (now.as_nanos() << 64)
                | ((std::process::id() as u128) << 32)
                | SEQ.fetch_add(1, Ordering::Relaxed) as u128,
        )
    }
    pub fn builtin(self) -> Option<(&'static str, [u8; 3])> {
        Some(match self {
            Self::White => ("纯白", [255; 3]),
            Self::Dark => ("暗夜", [26, 29, 36]),
            Self::Xuan => ("宣纸", [244, 236, 216]),
            Self::Green => ("护眼绿", [210, 227, 199]),
            Self::User(_) => return None,
        })
    }
}
impl From<PaperId> for String {
    fn from(id: PaperId) -> Self {
        match id {
            PaperId::White => "white".into(),
            PaperId::Dark => "dark".into(),
            PaperId::Xuan => "xuan".into(),
            PaperId::Green => "green".into(),
            PaperId::User(n) => format!("user:{n:032x}"),
        }
    }
}
impl TryFrom<String> for PaperId {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if let Some(id) = Self::BUILTIN.into_iter().find(|id| String::from(*id) == s) {
            return Ok(id);
        }
        s.strip_prefix("user:")
            .filter(|x| x.len() == 32 && x.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|v| u128::from_str_radix(v, 16).ok())
            .map(Self::User)
            .ok_or("无效的纸面 ID")
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum PaperChoice {
    #[default]
    Original,
    Preset(PaperId),
}
impl From<bool> for PaperChoice {
    fn from(old: bool) -> Self {
        if old {
            Self::Preset(PaperId::Dark)
        } else {
            Self::Original
        }
    }
}
impl From<PaperChoice> for String {
    fn from(v: PaperChoice) -> Self {
        match v {
            PaperChoice::Original => "original".into(),
            PaperChoice::Preset(id) => id.into(),
        }
    }
}
impl TryFrom<String> for PaperChoice {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "original" {
            Ok(Self::Original)
        } else {
            Ok(Self::Preset(s.try_into()?))
        }
    }
}
impl From<PictureGround> for String {
    fn from(g: PictureGround) -> Self {
        use PictureGround::*;
        match g {
            White => "white",
            Black => "black",
            Theme => "theme",
            Transparent => "transparent",
            DarkTransparent => "dark_transparent",
            Paper(id) => return format!("paper:{}", String::from(id)),
        }
        .into()
    }
}
impl TryFrom<String> for PictureGround {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        use PictureGround::*;
        Ok(match s.as_str() {
            "white" => White,
            "black" => Black,
            "theme" => Theme,
            "transparent" => Transparent,
            "dark_transparent" => DarkTransparent,
            _ => Paper(PaperId::try_from(
                s.strip_prefix("paper:").ok_or("无效的图片背景")?.to_owned(),
            )?),
        })
    }
}

// 新旧键共存也只读新值。保留默认 original，才能被工作区显式覆盖。
pub(super) mod wire {
    use super::*;
    #[derive(Deserialize)]
    struct Input {
        paper_preset: Option<PaperChoice>,
        dark_invert: Option<bool>,
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PaperChoice, D::Error> {
        let v = Input::deserialize(d)?;
        Ok(v.paper_preset
            .unwrap_or_else(|| v.dark_invert.unwrap_or(false).into()))
    }
    pub fn serialize<S: Serializer>(choice: &PaperChoice, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map([("paper_preset", choice)])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaperPreset {
    pub id: PaperId,
    pub name: String,
    pub paper_color: [u8; 3],
    #[serde(default = "yes")]
    pub auto_text_color: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<[u8; 3]>,
}
impl AppConfig {
    pub fn paper(&self, id: PaperId) -> Option<PaperPreset> {
        if let Some((name, paper_color)) = id.builtin() {
            Some(PaperPreset {
                id,
                name: name.into(),
                paper_color,
                auto_text_color: true,
                text_color: None,
            })
        } else {
            self.paper_presets.iter().find(|p| p.id == id).cloned()
        }
    }
    pub fn papers(&self) -> impl Iterator<Item = PaperPreset> + '_ {
        PaperId::BUILTIN
            .into_iter()
            .filter_map(|id| self.paper(id))
            .chain(self.paper_presets.iter().cloned())
    }
    pub fn has_paper(&self, id: PaperId) -> bool {
        id.builtin().is_some() || self.paper_presets.iter().any(|p| p.id == id)
    }
    pub fn missing_paper(&self, p: &WindowPrefs) -> bool {
        matches!(p.paper_preset,PaperChoice::Preset(id) if !self.has_paper(id))
            || matches!(p.pictures.ground,PictureGround::Paper(id) if !self.has_paper(id))
    }
    pub(super) fn validate_papers(&self) -> Result<()> {
        let mut ids = std::collections::BTreeSet::new();
        for p in &self.paper_presets {
            anyhow::ensure!(
                p.id.builtin().is_none()
                    && ids.insert(p.id)
                    && !p.name.trim().is_empty()
                    && !p.name.chars().any(char::is_control)
                    && p.name.chars().count() <= 40,
                "纸面预设名称或 ID 无效"
            );
        }
        Ok(())
    }
    pub fn remove_paper(&mut self, id: PaperId) -> Result<()> {
        anyhow::ensure!(
            id.builtin().is_none() && self.paper(id).is_some(),
            "不能删除该预设"
        );
        self.paper_presets.retain(|p| p.id != id);
        self.clear_paper_references(id)
    }
    pub(super) fn clear_paper_references(&mut self, id: PaperId) -> Result<()> {
        self.normalize()?;
        let doc = PaperChoice::Preset(id);
        let img = PictureGround::Paper(id);
        if self.paper_preset == doc {
            self.paper_preset = Default::default();
        }
        if self.pictures.ground == img {
            self.pictures.ground = Default::default();
        }
        for w in &mut self.workspaces {
            if w.prefs.paper_preset == doc {
                w.overrides.fields.remove("paper_preset");
            }
            if w.prefs.pictures.ground == img {
                w.overrides.fields.remove("pictures.ground");
            }
        }
        self.normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_only_and_import_migrate_without_pin_or_data_loss() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("settings.toml");
        let src = r#"obsidian_default_migrated=true
dark_invert=true
[workbench.pdf_toolbar.invert]
order=77
visible=false
title="备用"
[[workspaces]]
name="A"
paths=[]
[workspaces.prefs]
[[workspaces]]
name="B"
id="b"
paths=[]
[workspaces.overrides]
dark_invert=false
[workspaces.overrides.workbench.page_menu.invert]
parent="more"
[[workspaces]]
name="C"
id="c"
paths=[]
[workspaces.overrides]
dark_invert=true
"#;
        fs::write(&file, src)?;
        let mut cfg = AppConfig::read_only(&file)?;
        assert_eq!(fs::read_to_string(&file)?, src);
        assert_eq!(cfg.paper_preset, PaperChoice::Preset(PaperId::Dark));
        let d = &cfg.workbench.surfaces[&Surface::PdfToolbar].nodes["paper"];
        assert_eq!(
            (d.order, d.visible, d.title.as_deref()),
            (Some(77), Some(false), Some("备用"))
        );
        assert_eq!(
            cfg.prefs(Some("B")).workbench.surfaces[&Surface::PageMenu].nodes["paper"]
                .parent
                .as_deref(),
            Some("more")
        );
        cfg.set_leaf(None, "paper_preset", "green")?;
        for (w, v) in [("A", "green"), ("B", "original"), ("C", "dark")] {
            assert_eq!(String::from(cfg.prefs(Some(w)).paper_preset), v);
        }
        let path = dir.path().join("w.asakoworkspace");
        for (ver, field) in [
            (1, "[workspace.prefs]"),
            (2, "id='id'\n[workspace.overrides]"),
        ] {
            fs::write(
                &path,
                format!(
                    "asakoview_workspace={ver}\n[workspace]\nname='X'\npaths=[]\n{field}\ndark_invert=true"
                ),
            )?;
            let w = cfg.import_workspace(&path)?;
            assert_eq!(w.prefs.paper_preset, PaperChoice::Preset(PaperId::Dark));
            w.save_as(&path)?;
            assert!(!fs::read_to_string(&path)?.contains("invert"));
        }
        cfg.normalize()?;
        cfg.save(&file)?;
        assert!(!fs::read_to_string(&file)?.contains("invert"));
        assert_eq!(AppConfig::load(&file)?, cfg);
        let mixed: AppConfig = toml::from_str("dark_invert=true\npaper_preset='xuan'")?;
        assert_eq!(mixed.paper_preset, PaperChoice::Preset(PaperId::Xuan));
        Ok(())
    }

    #[test]
    fn paper_merge_and_cleanup_leave_unrelated_missing_ids_alone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("settings.toml");
        let mut base = AppConfig::default();
        let id = PaperId::fresh();
        base.paper_presets.push(PaperPreset {
            id,
            name: "A".into(),
            paper_color: [1, 2, 3],
            auto_text_color: true,
            text_color: None,
        });
        base.add_workspace("w", vec![]);
        base.set_leaf(Some("w"), "pictures.ground", PictureGround::Paper(id))?;
        base.set_leaf(None, "paper_preset", id)?;
        base.set_leaf(None, "pictures.ground", "paper:green")?;
        base.save(&file)?;
        assert_eq!(AppConfig::load(&file)?, base);
        let mut a = base.clone();
        let mut b = base.clone();
        a.paper_presets[0].name = "B".into();
        b.paper_presets[0].paper_color = [2, 4, 7];
        a.merge_save(&base, &file)?;
        b.merge_save(&base, &file)?;
        let mut m = AppConfig::load(&file)?;
        assert_eq!(
            (&*m.paper_presets[0].name, m.paper_presets[0].paper_color),
            ("B", [2, 4, 7])
        );
        let missing = PaperId::fresh();
        m.set_leaf(Some("w"), "paper_preset", missing)?;
        assert!(m.missing_paper(m.prefs(Some("w"))));
        m.remove_paper(id)?;
        assert!(!m.is_overridden(Some("w"), "pictures.ground"));
        assert_eq!(
            m.prefs(Some("w")).paper_preset,
            PaperChoice::Preset(missing)
        );
        assert_eq!(m.paper_preset, PaperChoice::Original);
        m.save(&file)?;
        b.set_leaf(Some("w"), "paper_preset", id)?;
        b.merge_save(&base, &file)?;
        let cfg = AppConfig::load(&file)?;
        assert!(cfg.paper_presets.is_empty());
        assert_eq!(
            cfg.prefs(Some("w")).pictures.ground,
            PictureGround::Paper(PaperId::Green)
        );
        assert!(!cfg.is_overridden(Some("w"), "paper_preset"));
        Ok(())
    }
}
